//! Declarative multi-node DAG workflow engine.
//! Runs as a dedicated Supervisor loop branch for mode="workflow": the parent task orchestrates
//! child agent tasks (with isolated workspaces & existing self-repair loops), shell command nodes
//! and mobile verification nodes in topological order with bounded parallelism.

use crate::AppState;
use crate::mobile::{self, MobileVerifySpec};
use crate::supervisor::Supervisor;
use crate::types::{LaunchRequest, truncate_chars};
use crate::verify;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

pub use workstation_domain::{WorkflowNodeSpec, WorkflowSpec, default_graph_version};

pub use workstation_domain::{builtin_workflow, builtin_workflow_with_verify};

pub fn node_from_json(v: serde_json::Value) -> WorkflowNodeSpec {
    serde_json::from_value(v).unwrap_or_else(|_| WorkflowNodeSpec {
        id: "n".into(),
        title: "节点".into(),
        kind: "command".into(),
        goal: None,
        cwd: None,
        driver_kind: None,
        isolation_mode: None,
        verify_commands: Vec::new(),
        command: None,
        mobile: None,
        depends_on: Vec::new(),
        optional: None,
        timeout_sec: None,
        autonomy_profile: None,
        protected_paths: Vec::new(),
        locked: None,
        origin: None,
        notes: None,
        auto_retry: None,
        on_failure: None,
    })
}

pub use workstation_domain::{topo_layers, validate_dag};

pub fn merge_workflow_nodes(spec: &WorkflowSpec, runtime_rows: &[Value]) -> Vec<Value> {
    merge_workflow_nodes_with_children(spec, runtime_rows, &HashMap::new())
}

pub fn merge_workflow_nodes_dtos(
    spec: &WorkflowSpec,
    runtime_rows: &[Value],
    child_map: &HashMap<String, (String, i64)>,
) -> Vec<workstation_protocol::NodeViewDto> {
    spec.nodes
        .iter()
        .map(|n| {
            let row = runtime_rows
                .iter()
                .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()));
            let status = row
                .and_then(|r| r.get("status").and_then(Value::as_str))
                .unwrap_or("pending")
                .to_string();
            let child_tid: Option<String> = row
                .and_then(|r| r.get("childTaskId").and_then(Value::as_str))
                .map(|s| s.to_string());
            let child_info = child_tid.as_deref().and_then(|cid| child_map.get(cid));
            let child_status = child_info.map(|c| c.0.clone());
            let child_open_gates = child_info.map(|c| c.1).unwrap_or(0);
            let blocked_by_child_gate = status == "running"
                && (child_status.as_deref() == Some("waiting_gate") || child_open_gates > 0);
            workstation_protocol::build_node_view_dto(
                n,
                node_kind_label(&n.kind),
                workstation_protocol::NodeViewRuntime {
                    status,
                    child_task_id: child_tid,
                    child_status,
                    child_open_gates,
                    blocked_by_child_gate,
                    attempt: row
                        .and_then(|r| r.get("attempt").and_then(Value::as_i64))
                        .unwrap_or(0),
                    summary: row
                        .and_then(|r| r.get("summary").and_then(Value::as_str))
                        .unwrap_or("")
                        .to_string(),
                    updated_at: row
                        .and_then(|r| r.get("updatedAt").and_then(Value::as_i64))
                        .unwrap_or(0),
                },
            )
        })
        .collect()
}

pub fn merge_workflow_nodes_with_children(
    spec: &WorkflowSpec,
    runtime_rows: &[Value],
    child_map: &HashMap<String, (String, i64)>,
) -> Vec<Value> {
    merge_workflow_nodes_dtos(spec, runtime_rows, child_map)
        .into_iter()
        .filter_map(|d| serde_json::to_value(d).ok())
        .collect()
}

pub fn interpolate_text(
    text: &str,
    goal: &str,
    cwd: &str,
    node_id: &str,
    node_title: &str,
) -> String {
    text.replace("{{goal}}", goal)
        .replace("{{task.goal}}", goal)
        .replace("{{task.cwd}}", cwd)
        .replace("{{node.id}}", node_id)
        .replace("{{node.title}}", node_title)
}

pub use workstation_domain::downstream_closure;

use crate::types::GateChoice;
use crate::workspace::PreparedWorkspace;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::Duration;

#[derive(Debug, Clone, Copy, Default)]
pub struct WorkflowWakeupStats {
    pub workflow_loop_ticks: u64,
    pub child_status_wakeups: u64,
    pub cancel_mirror_wakeups: u64,
}

static WORKFLOW_LOOP_TICKS: AtomicU64 = AtomicU64::new(0);
static CHILD_STATUS_WAKEUPS: AtomicU64 = AtomicU64::new(0);
static CANCEL_MIRROR_WAKEUPS: AtomicU64 = AtomicU64::new(0);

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

const WORKFLOW_LOOP_FALLBACK_INTERVAL: Duration = Duration::from_secs(30);
const CHILD_STATUS_FALLBACK_INTERVAL: Duration = Duration::from_secs(30);

fn is_child_hold_status(status: &str) -> bool {
    matches!(
        status,
        "waiting_gate" | "budget_exhausted" | "stagnated" | "paused"
    )
}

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
        Box::pin(async move {
            execute_node_inner(
                self,
                req.parent_task_id,
                req.node,
                req.attempt,
                req.base_cwd,
                req.upstream_md,
                req.prev_summary,
                req.directives_md,
                req.parent_context,
                req.cancel,
                req.cancel_rx,
            )
            .await
        })
    }
}

pub fn node_kind_label(kind: &str) -> &'static str {
    match kind {
        "agent" => "智能体实现",
        "command" => "命令验证",
        "mobile" => "移动端验收",
        "gate" => "人工审批门禁",
        _ => "节点",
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

fn union_strings(a: &[String], b: &[String]) -> Vec<String> {
    let mut out = a.to_vec();
    for x in b {
        if !x.trim().is_empty() && !out.contains(x) {
            out.push(x.clone());
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
async fn execute_node_inner(
    state: Arc<AppState>,
    parent_task_id: String,
    node: WorkflowNodeSpec,
    attempt: i64,
    base_cwd: String,
    upstream_md: String,
    prev_summary: String,
    directives_md: String,
    pctx: ParentContext,
    cancel: Arc<AtomicBool>,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
) -> NodeOutcome {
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
    let timeout_secs = node.timeout_sec.unwrap_or(45 * 60).clamp(10, 4 * 60 * 60);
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
            let raw_goal = if node.goal.as_deref().unwrap_or("").trim().is_empty() {
                format!(
                    "完成工作流节点「{}」\n\n请基于当前工作区最新代码状态推进实现并完成交付。",
                    node.title
                )
            } else {
                node.goal.clone().unwrap()
            };
            let mut base_goal = interpolate_text(
                &raw_goal,
                &pctx.objective,
                &pctx.base_cwd,
                &node.id,
                &node.title,
            );
            if !pctx.objective.trim().is_empty() && !base_goal.contains(pctx.objective.trim()) {
                base_goal.push_str(&format!(
                    "\n\n## 父工作流总目标（本节点是其组成部分，交付需服务于整体目标）\n{}",
                    truncate_chars(&pctx.objective, 1500)
                ));
            }
            if let Some(notes) = node.notes.as_deref().filter(|s| !s.trim().is_empty()) {
                let interpolated_notes = interpolate_text(
                    notes,
                    &pctx.objective,
                    &pctx.base_cwd,
                    &node.id,
                    &node.title,
                );
                base_goal.push_str(&format!(
                    "\n\n## 本节点编排备注与验收要点\n{}",
                    truncate_chars(&interpolated_notes, 2000)
                ));
            }
            if attempt > 1 && !prev_summary.trim().is_empty() {
                base_goal.push_str(&format!(
                    "\n\n## 上一轮本节点尝试未通过原因（请务必分析并避免重蹈覆辙）\n{}",
                    truncate_chars(&prev_summary, 2500)
                ));
            }
            if !upstream_md.trim().is_empty() {
                base_goal.push_str(&format!(
                    "\n\n## 上游节点交付摘要（已验证结论，避免重复摸索）\n{}",
                    truncate_chars(&upstream_md, 7000)
                ));
            }
            if !directives_md.trim().is_empty() {
                base_goal.push_str(&format!(
                    "\n\n## 用户在编排过程中的补充指令（优先参考）\n{}",
                    truncate_chars(&directives_md, 3000)
                ));
            }
            base_goal.push_str("\n\n(注：你是父工作流的子任务节点，与同一集成工作区的上下游节点共享代码成果；只负责本节点职责并通过独立验收。)");

            let driver_kind = node
                .driver_kind
                .clone()
                .or(Some(pctx.driver_kind.clone()))
                .filter(|s| !s.trim().is_empty());
            let iso = node
                .isolation_mode
                .clone()
                .unwrap_or_else(|| "in-place".into());
            let req = LaunchRequest {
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
                mobile: None,
                workflow_spec: None,
                template_id: None,
                template_version: None,
                workflow_layout: None,
            };
            let (child, _) = match state.store.create_task(&req, "autonomy").await {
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
            if state.supervisor.is_local_trusted(&parent_task_id) {
                state.supervisor.authorize_local_task(&child_id);
                state
                    .store
                    .meta_set(&format!("task_origin:{}", child_id), "local")
                    .await
                    .ok();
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

            state
                .store
                .upsert_workflow_node(
                    &parent_task_id,
                    &node.id,
                    &node.title,
                    &node.kind,
                    "running",
                    Some(&child_id),
                    "子任务已启动",
                    Some(attempt),
                )
                .await
                .ok();
            state.hub.publish_push("overview", json!({ "reason": "workflow_child_started", "taskId": parent_task_id, "childTaskId": child_id, "nodeId": node.id }));

            let child_rt = state.supervisor.get_or_create_rt(&child_id).await;
            let mut status_rx = child_rt.status_tx.subscribe();

            if state
                .supervisor
                .spawn_loop(state.clone(), &child_id, None)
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
                return NodeOutcome { node_id: node.id.clone(), attempt, ok: false, cancelled: false, infra_busy: false, summary: "命令节点未配置命令（节点 command / verifyCommands / 父级验收命令均为空且未探测到默认命令），拒绝默认放行；请编辑节点命令后重跑或人工跳过".into(), child_task_id: None };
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
            let tools = mobile::MobileToolBins::from(&state.config);
            let policy_profile = state
                .supervisor
                .effective_verify_policy_profile(&parent_task_id, &pctx.autonomy_profile);
            let res = mobile::run_mobile_verify_with_policy(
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

struct RunningNode {
    target_cwd: String,
}

pub async fn run_workflow_loop(
    sup: &Supervisor,
    state: &Arc<AppState>,
    task_id: &str,
    rt: &Arc<crate::supervisor::TaskRuntime>,
    ws_ref: &PreparedWorkspace,
    first_prompt: Option<String>,
    executor: Arc<dyn WorkflowNodeExecutor>,
) -> anyhow::Result<()> {
    let clock = sup.clock.clone();
    let task = state
        .store
        .get_task(task_id)
        .await
        .map_err(|e| anyhow::anyhow!(e.message))?
        .ok_or_else(|| anyhow::anyhow!("workflow task not found"))?;
    let base_cwd = ws_ref.effective_cwd.clone();
    let parent_mobile = state.store.get_task_mobile_spec(task_id).await;

    if state.store.get_workflow_spec(task_id).await.is_none() {
        let s = builtin_workflow_with_verify(
            first_prompt.as_deref().unwrap_or(&task.objective),
            parent_mobile.clone(),
            &task.verify_commands,
        );
        state
            .store
            .set_task_workflow_spec(task_id, &serde_json::to_string(&s)?)
            .await
            .ok();
    }

    let initial_spec = load_spec(state, task_id).await.unwrap_or_else(|| {
        builtin_workflow_with_verify(
            &task.objective,
            parent_mobile.clone(),
            &task.verify_commands,
        )
    });
    if let Err(e) = validate_dag(&initial_spec) {
        state
            .store
            .patch_task(task_id, json!({ "status": "failed" }))
            .await
            .ok();
        state
            .store
            .append_event(
                Some(task_id.to_string()),
                None,
                "workflow_invalid",
                json!({ "error": e }),
            )
            .await
            .ok();
        return Ok(());
    }

    // Initialize rows ONLY for nodes that do not yet have a runtime row: never reset done/skipped/waiting_gate.
    let existing_rows = state.store.list_workflow_nodes(task_id).await;
    for n in &initial_spec.nodes {
        if !existing_rows
            .iter()
            .any(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()))
        {
            state
                .store
                .upsert_workflow_node(
                    task_id,
                    &n.id,
                    &n.title,
                    &n.kind,
                    "pending",
                    None,
                    "",
                    Some(0),
                )
                .await
                .ok();
        }
    }
    let rows_sync = state.store.list_workflow_nodes(task_id).await;
    sync_plan(&state.store, task_id, &initial_spec, &rows_sync).await;
    state
        .store
        .patch_task(task_id, json!({ "status": "running" }))
        .await
        .ok();
    let initial_gv = state.store.get_workflow_graph_version(task_id).await;
    state.store.append_event(Some(task_id.to_string()), None, "workflow_started", json!({ "name": initial_spec.name, "nodeCount": initial_spec.nodes.len(), "graphVersion": initial_gv, "integrationCwd": base_cwd })).await.ok();

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<NodeOutcome>();
    let mut running: HashMap<String, RunningNode> = HashMap::new();
    rt.node_cancels.lock().clear();

    let mut cached_graph_version: i64 = initial_gv;
    let mut cached_spec: WorkflowSpec = initial_spec;
    let mut cached_spec_by_id: HashMap<String, WorkflowNodeSpec> = cached_spec
        .nodes
        .iter()
        .map(|n| (n.id.clone(), n.clone()))
        .collect();
    let mut pending_outcome: Option<NodeOutcome> = None;
    let mut loop_cancel_rx = rt.cancel_tx.subscribe();

    'wf_loop: loop {
        WORKFLOW_LOOP_TICKS.fetch_add(1, Ordering::Relaxed);
        let notified = rt.wf_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        if rt.flags.cancel_requested.load(Ordering::SeqCst)
            || rt.cancel_signal.load(Ordering::SeqCst)
        {
            rt.set_cancel(true);
            for r in state.store.list_workflow_nodes(task_id).await.iter() {
                if r.get("status").and_then(Value::as_str) == Some("running") {
                    if let Some(cid) = r.get("childTaskId").and_then(Value::as_str) {
                        state.supervisor.cancel_task(state, cid).await.ok();
                    }
                    let nid = r.get("nodeId").and_then(Value::as_str).unwrap_or("");
                    let nt = r.get("title").and_then(Value::as_str).unwrap_or(nid);
                    let nk = r.get("kind").and_then(Value::as_str).unwrap_or("agent");
                    if !nid.is_empty() {
                        state
                            .store
                            .upsert_workflow_node(
                                task_id,
                                nid,
                                nt,
                                nk,
                                "cancelled",
                                None,
                                "工作流已取消",
                                None,
                            )
                            .await
                            .ok();
                    }
                }
            }
            state
                .store
                .cancel_open_workflow_gates(task_id, "工作流已取消")
                .await
                .ok();
            state
                .store
                .update_task_status(task_id, "cancelled", Some("task_cancelled"))
                .await
                .ok();
            state.hub.publish_push(
                "overview",
                json!({ "reason": "task_cancelled", "taskId": task_id }),
            );
            return Ok(());
        }

        let cur_gv = state.store.get_workflow_graph_version(task_id).await;
        if cur_gv != cached_graph_version {
            let Some(new_spec) = load_spec(state, task_id).await else {
                state
                    .store
                    .patch_task(task_id, json!({ "status": "failed" }))
                    .await
                    .ok();
                state
                    .store
                    .append_event(
                        Some(task_id.to_string()),
                        None,
                        "task_failed",
                        json!({ "error": "工作流 spec 丢失或解析失败" }),
                    )
                    .await
                    .ok();
                return Ok(());
            };
            if let Err(e) = validate_dag(&new_spec) {
                state
                    .store
                    .patch_task(task_id, json!({ "status": "failed" }))
                    .await
                    .ok();
                state
                    .store
                    .append_event(
                        Some(task_id.to_string()),
                        None,
                        "task_failed",
                        json!({ "error": format!("动态图拓扑校验失败: {}", e) }),
                    )
                    .await
                    .ok();
                return Ok(());
            }
            cached_spec_by_id = new_spec
                .nodes
                .iter()
                .map(|n| (n.id.clone(), n.clone()))
                .collect();
            cached_spec = new_spec;
            cached_graph_version = cur_gv;
        }
        let spec = &cached_spec;
        let spec_by_id = &cached_spec_by_id;

        // Insert DB rows for newly added spec nodes without touching existing statuses.
        let mut rows = state.store.list_workflow_nodes(task_id).await;
        let mut rows_dirty = false;
        for n in &spec.nodes {
            if !rows
                .iter()
                .any(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()))
            {
                state
                    .store
                    .upsert_workflow_node(
                        task_id,
                        &n.id,
                        &n.title,
                        &n.kind,
                        "pending",
                        None,
                        "",
                        Some(0),
                    )
                    .await
                    .ok();
                rows_dirty = true;
            }
        }

        // Drain node outcomes; ignore stale outcomes (node retried, cancelled or removed meanwhile).
        let mut outcomes = Vec::new();
        if let Some(first) = pending_outcome.take() {
            outcomes.push(first);
        }
        while let Ok(out) = out_rx.try_recv() {
            outcomes.push(out);
        }
        for out in outcomes {
            running.remove(&out.node_id);
            rt.node_cancels.lock().remove(&out.node_id);
            let Some(node) = spec_by_id.get(&out.node_id) else {
                continue;
            };
            if rows_dirty {
                rows = state.store.list_workflow_nodes(task_id).await;
                rows_dirty = false;
            }
            let cur_row = rows
                .iter()
                .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(out.node_id.as_str()));
            let (cur_st, cur_att) = cur_row
                .as_ref()
                .map(|r| {
                    (
                        r.get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        r.get("attempt").and_then(Value::as_i64).unwrap_or(0),
                    )
                })
                .unwrap_or_default();
            if cur_st != "running" || cur_att != out.attempt {
                state.store.append_event(Some(task_id.to_string()), None, "workflow_stale_outcome_ignored", json!({ "nodeId": out.node_id, "outcomeAttempt": out.attempt, "currentStatus": cur_st, "currentAttempt": cur_att })).await.ok();
                continue;
            }

            if out.cancelled {
                state
                    .store
                    .upsert_workflow_node(
                        task_id,
                        &out.node_id,
                        &node.title,
                        &node.kind,
                        "cancelled",
                        out.child_task_id.as_deref(),
                        &out.summary,
                        None,
                    )
                    .await
                    .ok();
                state
                    .store
                    .append_event(
                        Some(task_id.to_string()),
                        None,
                        "workflow_node_cancelled",
                        json!({ "nodeId": out.node_id, "summary": out.summary }),
                    )
                    .await
                    .ok();
            } else if out.ok {
                state
                    .store
                    .upsert_workflow_node(
                        task_id,
                        &out.node_id,
                        &node.title,
                        &node.kind,
                        "done",
                        out.child_task_id.as_deref(),
                        &out.summary,
                        None,
                    )
                    .await
                    .ok();
                state
                    .store
                    .upsert_hypothesis(
                        task_id,
                        &format!("wf_{}", out.node_id),
                        &format!("工作流节点「{}」达成目标", node.title),
                        "supported",
                        &out.summary,
                    )
                    .await
                    .ok();
                state.store.append_event(Some(task_id.to_string()), None, "workflow_node_done", json!({ "nodeId": out.node_id, "kind": node.kind, "attempt": out.attempt, "summary": out.summary })).await.ok();
            } else {
                state
                    .store
                    .upsert_hypothesis(
                        task_id,
                        &format!("wf_{}", out.node_id),
                        &format!("工作流节点「{}」本轮尝试可达成", node.title),
                        "rejected",
                        &out.summary,
                    )
                    .await
                    .ok();
                state.store.append_event(Some(task_id.to_string()), None, "workflow_node_failed", json!({ "nodeId": out.node_id, "infraBusy": out.infra_busy, "attempt": out.attempt, "summary": out.summary })).await.ok();
                match apply_node_failure_policy(
                    state,
                    task_id,
                    node,
                    out.attempt,
                    out.child_task_id.as_deref(),
                    &out.summary,
                    out.infra_busy,
                )
                .await
                {
                    FailureOutcome::Handled => {}
                    FailureOutcome::TerminateWorkflow(reason) => {
                        finalize_workflow_failed(state, task_id, spec, &node.id, &reason, rt).await;
                        return Ok(());
                    }
                }
            }
            rows = state.store.list_workflow_nodes(task_id).await;
            rows_dirty = false;
            sync_plan(&state.store, task_id, spec, &rows).await;
            state.hub.publish_push(
                "overview",
                json!({ "reason": "workflow_progress", "taskId": task_id }),
            );
        }

        // Consume resolved unconsumed gates via SQL consumed_at IS NULL (no meta keys, no history scans).
        let resolved_gates = state
            .store
            .list_unconsumed_resolved_gates(
                task_id,
                &["workflow_node_failed", "workflow_approval", "budget"],
            )
            .await;
        for (g, ctx) in resolved_gates {
            if rt.flags.cancel_requested.load(Ordering::SeqCst)
                || rt.cancel_signal.load(Ordering::SeqCst)
            {
                break;
            }
            match g.kind.as_str() {
                "workflow_node_failed" | "workflow_approval" => {
                    let nid = ctx
                        .get("nodeId")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let Some(n) = spec_by_id.get(&nid).cloned() else {
                        state
                            .store
                            .mark_gates_consumed(std::slice::from_ref(&g.id))
                            .await
                            .ok();
                        continue;
                    };
                    if rows_dirty {
                        rows = state.store.list_workflow_nodes(task_id).await;
                        rows_dirty = false;
                    }
                    let Some(row) = rows
                        .iter()
                        .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(nid.as_str()))
                    else {
                        state
                            .store
                            .mark_gates_consumed(std::slice::from_ref(&g.id))
                            .await
                            .ok();
                        continue;
                    };
                    if row.get("status").and_then(Value::as_str) != Some("waiting_gate") {
                        state
                            .store
                            .mark_gates_consumed(std::slice::from_ref(&g.id))
                            .await
                            .ok();
                        continue;
                    }
                    let row_att = row.get("attempt").and_then(Value::as_i64).unwrap_or(0);
                    let ctx_att = ctx
                        .get("nodeAttempt")
                        .and_then(Value::as_i64)
                        .unwrap_or(row_att);
                    if ctx_att != row_att {
                        state
                            .store
                            .mark_gates_consumed(std::slice::from_ref(&g.id))
                            .await
                            .ok();
                        continue;
                    }

                    if g.kind == "workflow_approval" {
                        match g.choice.as_deref().unwrap_or("") {
                            "approve" => {
                                state
                                    .store
                                    .upsert_workflow_node(
                                        task_id,
                                        &nid,
                                        &n.title,
                                        &n.kind,
                                        "done",
                                        None,
                                        "人工审批门禁已通过，继续下游",
                                        None,
                                    )
                                    .await
                                    .ok();
                                state
                                    .store
                                    .upsert_hypothesis(
                                        task_id,
                                        &format!("wf_{}", nid),
                                        &format!("人工审批节点「{}」已获批准", n.title),
                                        "supported",
                                        "人工审批通过",
                                    )
                                    .await
                                    .ok();
                                state.store.append_event(Some(task_id.to_string()), None, "workflow_node_done", json!({ "nodeId": nid, "kind": n.kind, "attempt": row_att, "approval": true, "summary": "人工审批门禁已通过" })).await.ok();
                                state.store.append_event(Some(task_id.to_string()), None, "workflow_gate_consumed", json!({ "gateId": g.id, "nodeId": nid, "action": "approve" })).await.ok();
                                state
                                    .store
                                    .mark_gates_consumed(std::slice::from_ref(&g.id))
                                    .await
                                    .ok();
                                rows_dirty = true;
                            }
                            "skip_node" => {
                                state
                                    .store
                                    .upsert_workflow_node(
                                        task_id,
                                        &nid,
                                        &n.title,
                                        &n.kind,
                                        "skipped",
                                        None,
                                        "人工知情跳过此审批门禁",
                                        None,
                                    )
                                    .await
                                    .ok();
                                state.store.append_event(Some(task_id.to_string()), None, "workflow_gate_consumed", json!({ "gateId": g.id, "nodeId": nid, "action": "skip_node" })).await.ok();
                                state
                                    .store
                                    .mark_gates_consumed(std::slice::from_ref(&g.id))
                                    .await
                                    .ok();
                                rows_dirty = true;
                            }
                            "reject" => {
                                state
                                    .store
                                    .mark_gates_consumed(std::slice::from_ref(&g.id))
                                    .await
                                    .ok();
                                let prev = row.get("summary").and_then(Value::as_str).unwrap_or("");
                                state
                                    .store
                                    .upsert_workflow_node(
                                        task_id,
                                        &nid,
                                        &n.title,
                                        &n.kind,
                                        "failed",
                                        None,
                                        &format!(
                                            "审批被驳回（原说明：{}）",
                                            truncate_chars(prev, 200)
                                        ),
                                        None,
                                    )
                                    .await
                                    .ok();
                                let reason = format!("审批门禁「{}」被人工驳回", n.title);
                                finalize_workflow_failed(state, task_id, spec, &nid, &reason, rt)
                                    .await;
                                return Ok(());
                            }
                            _ => continue,
                        }
                    } else {
                        match g.choice.as_deref().unwrap_or("") {
                            "retry_node" => {
                                state
                                    .store
                                    .upsert_workflow_node(
                                        task_id,
                                        &nid,
                                        &n.title,
                                        &n.kind,
                                        "pending",
                                        None,
                                        "人工批准重试此节点",
                                        None,
                                    )
                                    .await
                                    .ok();
                                state.store.append_event(Some(task_id.to_string()), None, "workflow_gate_consumed", json!({ "gateId": g.id, "nodeId": nid, "action": "retry_node" })).await.ok();
                                state
                                    .store
                                    .mark_gates_consumed(std::slice::from_ref(&g.id))
                                    .await
                                    .ok();
                                rows_dirty = true;
                            }
                            "skip_node" => {
                                state
                                    .store
                                    .upsert_workflow_node(
                                        task_id,
                                        &nid,
                                        &n.title,
                                        &n.kind,
                                        "skipped",
                                        None,
                                        "人工批准跳过此节点继续下游",
                                        None,
                                    )
                                    .await
                                    .ok();
                                state.store.append_event(Some(task_id.to_string()), None, "workflow_gate_consumed", json!({ "gateId": g.id, "nodeId": nid, "action": "skip_node" })).await.ok();
                                state
                                    .store
                                    .mark_gates_consumed(std::slice::from_ref(&g.id))
                                    .await
                                    .ok();
                                rows_dirty = true;
                            }
                            "fail_workflow" => {
                                state
                                    .store
                                    .mark_gates_consumed(std::slice::from_ref(&g.id))
                                    .await
                                    .ok();
                                state
                                    .store
                                    .upsert_workflow_node(
                                        task_id,
                                        &nid,
                                        &n.title,
                                        &n.kind,
                                        "failed",
                                        None,
                                        "人工裁决标记失败并终止工作流",
                                        None,
                                    )
                                    .await
                                    .ok();
                                let reason = format!(
                                    "节点「{}」未通过，人工选择标记失败并终止工作流",
                                    n.title
                                );
                                finalize_workflow_failed(state, task_id, spec, &nid, &reason, rt)
                                    .await;
                                return Ok(());
                            }
                            "abort" => {
                                state
                                    .store
                                    .mark_gates_consumed(std::slice::from_ref(&g.id))
                                    .await
                                    .ok();
                                state
                                    .store
                                    .append_event(
                                        Some(task_id.to_string()),
                                        None,
                                        "workflow_gate_consumed",
                                        json!({ "gateId": g.id, "nodeId": nid, "action": "abort" }),
                                    )
                                    .await
                                    .ok();
                                rt.flags.cancel_requested.store(true, Ordering::SeqCst);
                                rt.set_cancel(true);
                                continue 'wf_loop;
                            }
                            _ => continue,
                        }
                    }
                }
                "budget" => {
                    if !ctx
                        .get("workflowBudget")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    {
                        state
                            .store
                            .mark_gates_consumed(std::slice::from_ref(&g.id))
                            .await
                            .ok();
                        continue;
                    }
                    match g.choice.as_deref().unwrap_or("") {
                        "continue_more" => {
                            let b = state
                                .store
                                .get_task(task_id)
                                .await
                                .ok()
                                .flatten()
                                .and_then(|t| t.budget_usd)
                                .unwrap_or(0.0);
                            let next_b = (b + if b > 0.0 { b } else { 5.0 }).max(1.0);
                            state
                                .store
                                .patch_task(task_id, json!({ "budgetUsd": next_b }))
                                .await
                                .ok();
                            state
                                .store
                                .mark_gates_consumed(std::slice::from_ref(&g.id))
                                .await
                                .ok();
                        }
                        "abort" => {
                            state
                                .store
                                .mark_gates_consumed(std::slice::from_ref(&g.id))
                                .await
                                .ok();
                            rt.flags.cancel_requested.store(true, Ordering::SeqCst);
                            rt.set_cancel(true);
                            continue 'wf_loop;
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }

        // Aggregate child spend onto parent task cost ledger.
        let child_spent = state.store.sum_child_spent(task_id).await;
        let parent_task_now = state.store.get_task(task_id).await.ok().flatten();
        if let Some(pt) = &parent_task_now
            && (pt.spent_usd - child_spent).abs() > 1e-9
        {
            state
                .store
                .patch_task(task_id, json!({ "spentUsd": child_spent }))
                .await
                .ok();
        }

        if rows_dirty {
            rows = state.store.list_workflow_nodes(task_id).await;
            rows_dirty = false;
        }
        let mut status_map: HashMap<String, (String, i64)> = HashMap::new();
        for r in &rows {
            let id = r
                .get("nodeId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let st = r
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("pending")
                .to_string();
            let att = r.get("attempt").and_then(Value::as_i64).unwrap_or(0);
            status_map.insert(id, (st, att));
        }

        let open_parent_gates = state
            .store
            .list_gates(Some("open".into()), Some(task_id.to_string()), 200)
            .await
            .unwrap_or_default();
        if let Some(pt) = &parent_task_now {
            if !open_parent_gates.is_empty()
                && pt.status != "waiting_gate"
                && !matches!(pt.status.as_str(), "cancelled" | "done" | "failed")
            {
                state
                    .store
                    .patch_task(task_id, json!({ "status": "waiting_gate" }))
                    .await
                    .ok();
            } else if open_parent_gates.is_empty() && pt.status == "waiting_gate" {
                state
                    .store
                    .patch_task(task_id, json!({ "status": "running" }))
                    .await
                    .ok();
            }
        }

        let max_parallel = match spec.max_parallel {
            Some(mp) => mp.clamp(1, 16),
            None => state
                .store
                .meta_get("workflow.maxParallel")
                .await
                .and_then(|s| s.trim().trim_matches('"').parse::<usize>().ok())
                .unwrap_or(3)
                .clamp(1, 16),
        };
        let budget_exceeded = parent_task_now
            .as_ref()
            .and_then(|t| t.budget_usd)
            .map(|b| child_spent >= b)
            .unwrap_or(false);
        let has_open_budget_gate = open_parent_gates.iter().any(|g| g.kind == "budget");
        let mut created_open_gate = false;
        if budget_exceeded && !has_open_budget_gate {
            let b = parent_task_now
                .as_ref()
                .and_then(|t| t.budget_usd)
                .unwrap_or(0.0);
            let last_base = state.store.last_workflow_budget_gate_base(task_id).await;
            let already_asked_for_b = last_base.map(|lb| (lb - b).abs() < 1e-9).unwrap_or(false);
            if !already_asked_for_b {
                let g_res = state.store.create_gate(
                    Some(task_id.to_string()), "budget", "工作流累计成本已达预算上限",
                    &format!("当前子任务累计花费 ${:.4}，父工作流预算上限 ${:.4}。已暂停调度新的待执行节点（执行中节点不受影响）。可选择追加预算或终止工作流。", child_spent, b),
                    "medium", &json!({ "kind": "workflow_budget", "spentUsd": child_spent, "budgetUsd": b }),
                    vec![
                        GateChoice { id: "continue_more".into(), label: "追加一倍预算继续".into() },
                        GateChoice { id: "abort".into(), label: "终止整个工作流".into() },
                    ], Some("continue_more".into()),
                    json!({ "workflowBudget": true, "budgetBase": b }),
                    Some(format!("wf-budget:{}:{:x}", task_id, b.to_bits())),
                ).await;
                if let Ok((g, _)) = g_res {
                    created_open_gate = true;
                    state.hub.publish_push("overview", json!({ "reason": "workflow_budget_gate", "gateId": g.id, "taskId": task_id }));
                }
            }
        }

        // Peek queued directives WITHOUT consuming them in DB. Only mark consumed once an agent node
        // is actually spawned with the directive text embedded in its prompt.
        let queued_steer = state.store.peek_queued_steer(task_id, 20).await;
        let mut directives_lines: Vec<String> = Vec::new();
        let mut queued_steer_ids: Vec<String> = Vec::new();
        for (sid, txt) in &queued_steer {
            if !txt.trim().is_empty() {
                directives_lines.push(txt.trim().to_string());
                queued_steer_ids.push(sid.clone());
            }
        }
        let directives_md = directives_lines.join("\n\n");
        let mut delivered_steer_ids: Vec<String> = Vec::new();

        let pctx = ParentContext {
            verify_commands: parent_task_now
                .as_ref()
                .map(|t| t.verify_commands.clone())
                .unwrap_or_default(),
            protected_paths: parent_task_now
                .as_ref()
                .map(|t| t.protected_paths.clone())
                .unwrap_or_default(),
            autonomy_profile: parent_task_now
                .as_ref()
                .map(|t| t.autonomy_profile.clone())
                .unwrap_or_else(|| "A2".into()),
            driver_kind: parent_task_now
                .as_ref()
                .map(|t| t.driver_kind.clone())
                .unwrap_or_else(|| "omp-rpc".into()),
            max_attempts: parent_task_now
                .as_ref()
                .map(|t| t.max_attempts)
                .unwrap_or(4),
            mobile: parent_mobile.clone(),
            objective: parent_task_now
                .as_ref()
                .map(|t| t.objective.clone())
                .unwrap_or_else(|| task.objective.clone()),
            base_cwd: base_cwd.clone(),
        };

        if !budget_exceeded {
            for n in &spec.nodes {
                if running.contains_key(&n.id) {
                    continue;
                }
                let (cur_st, att) = status_map
                    .get(&n.id)
                    .cloned()
                    .unwrap_or(("pending".into(), 0));
                if cur_st != "pending" {
                    continue;
                }
                let deps_ok = n.depends_on.iter().all(|d| {
                    matches!(
                        status_map.get(d).map(|x| x.0.as_str()),
                        Some("done") | Some("skipped")
                    )
                });
                if !deps_ok {
                    continue;
                }

                if n.kind == "gate" {
                    let new_attempt = att + 1;
                    let goal_txt = n.goal.clone().unwrap_or_default();
                    let summary_txt = if goal_txt.trim().is_empty() {
                        format!(
                            "请审阅「{}」前置成果后决定是否放行下游。批准后本节点完成并继续；知情跳过将记录审计；驳回将终止工作流并标记失败。",
                            n.title
                        )
                    } else {
                        interpolate_text(&goal_txt, &pctx.objective, &base_cwd, &n.id, &n.title)
                    };
                    // Persist waiting_gate before creating the open gate so concurrent readers
                    // never observe an open workflow_approval gate while the node is still pending.
                    state
                        .store
                        .upsert_workflow_node(
                            task_id,
                            &n.id,
                            &n.title,
                            &n.kind,
                            "waiting_gate",
                            None,
                            "等待人工审批门禁裁决",
                            Some(new_attempt),
                        )
                        .await
                        .ok();
                    let created = state.store.create_gate(
                        Some(task_id.to_string()), "workflow_approval", &format!("审批门禁：{}", n.title),
                        &summary_txt, "medium",
                        &json!({ "kind": "workflow_approval", "nodeId": n.id }),
                        vec![
                            GateChoice { id: "approve".into(), label: "批准通过，继续下游".into() },
                            GateChoice { id: "skip_node".into(), label: "知情跳过此审批并继续".into() },
                            GateChoice { id: "reject".into(), label: "驳回并终止工作流（标记失败）".into() },
                        ], Some("approve".into()),
                        json!({ "nodeId": n.id, "nodeAttempt": new_attempt, "workflowApproval": true }),
                        Some(format!("wfap:{}:{}:a{}", task_id, n.id, new_attempt)),
                    ).await;
                    match created {
                        Ok((g, _)) => {
                            created_open_gate = true;
                            rows_dirty = true;
                            status_map.insert(n.id.clone(), ("waiting_gate".into(), new_attempt));
                            state.store.append_event(Some(task_id.to_string()), None, "workflow_approval_requested", json!({ "nodeId": n.id, "gateId": g.id, "attempt": new_attempt })).await.ok();
                            state.hub.publish_push("overview", json!({ "reason": "workflow_approval_gate", "gateId": g.id, "taskId": task_id, "nodeId": n.id }));
                        }
                        Err(e) => {
                            state
                                .store
                                .upsert_workflow_node(
                                    task_id,
                                    &n.id,
                                    &n.title,
                                    &n.kind,
                                    "pending",
                                    None,
                                    "",
                                    Some(att),
                                )
                                .await
                                .ok();
                            eprintln!("workflow approval gate create failed: {}", e.message);
                        }
                    }
                    continue;
                }

                if running.len() >= max_parallel {
                    continue;
                }
                let target_cwd_s = match resolve_node_cwd(n.cwd.as_deref(), &base_cwd) {
                    Ok(p) => p.to_string_lossy().into_owned(),
                    Err(e) => {
                        let new_attempt = att + 1;
                        state
                            .store
                            .upsert_workflow_node(
                                task_id,
                                &n.id,
                                &n.title,
                                &n.kind,
                                "failed",
                                None,
                                &e,
                                Some(new_attempt),
                            )
                            .await
                            .ok();
                        status_map.insert(n.id.clone(), ("failed".into(), new_attempt));
                        state
                            .store
                            .append_event(
                                Some(task_id.to_string()),
                                None,
                                "workflow_node_finished",
                                json!({
                                    "nodeId": n.id,
                                    "ok": false,
                                    "summary": e,
                                    "attempt": new_attempt
                                }),
                            )
                            .await
                            .ok();
                        continue;
                    }
                };
                if running.values().any(|r| r.target_cwd == target_cwd_s) {
                    // Conflict domain: two concurrently executing nodes must not mutate the same target directory.
                    continue;
                }

                let mut ups: Vec<String> = Vec::new();
                for d in &n.depends_on {
                    if let Some(r) = rows
                        .iter()
                        .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(d.as_str()))
                        && let Some(sm) = r
                            .get("summary")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    {
                        ups.push(format!("- {}: {}", d, truncate_chars(sm, 1600)));
                    }
                }
                let upstream_md = ups.join("\n");
                let prev_summary = rows
                    .iter()
                    .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()))
                    .and_then(|r| r.get("summary").and_then(Value::as_str))
                    .unwrap_or("")
                    .to_string();

                let new_attempt = att + 1;
                state
                    .store
                    .upsert_workflow_node(
                        task_id,
                        &n.id,
                        &n.title,
                        &n.kind,
                        "running",
                        None,
                        "",
                        Some(new_attempt),
                    )
                    .await
                    .ok();
                rows_dirty = true;
                running.insert(
                    n.id.clone(),
                    RunningNode {
                        target_cwd: target_cwd_s,
                    },
                );

                let exec_c = executor.clone();
                let n_clone = n.clone();
                let bcwd = base_cwd.clone();
                let pctx_c = pctx.clone();
                let dirs_c = if n.kind == "agent" && !directives_md.is_empty() {
                    if delivered_steer_ids.is_empty() {
                        delivered_steer_ids = queued_steer_ids.clone();
                    }
                    directives_md.clone()
                } else {
                    String::new()
                };
                let tx_c = out_tx.clone();
                let tid_c = task_id.to_string();
                let (node_cancel_tx, mut node_cancel_rx) = tokio::sync::watch::channel(false);
                rt.node_cancels.lock().insert(n.id.clone(), node_cancel_tx);
                let mut parent_cancel_rx = rt.cancel_tx.subscribe();
                let initial_cancel = rt.cancel_signal.load(Ordering::SeqCst);
                let eff_cancel = std::sync::Arc::new(AtomicBool::new(initial_cancel));
                let (eff_cancel_tx, eff_cancel_rx) = tokio::sync::watch::channel(initial_cancel);
                let eff_c_rel = eff_cancel.clone();
                let (done_tx, mut done_rx) = tokio::sync::oneshot::channel::<()>();
                tokio::spawn(async move {
                    if eff_c_rel.load(Ordering::SeqCst) {
                        return;
                    }
                    tokio::select! {
                        _ = &mut done_rx => {}
                        _ = crate::wait_for_true(&mut parent_cancel_rx) => {
                            CANCEL_MIRROR_WAKEUPS.fetch_add(1, Ordering::Relaxed);
                            eff_c_rel.store(true, Ordering::SeqCst);
                            let _ = eff_cancel_tx.send(true);
                        }
                        _ = crate::wait_for_true(&mut node_cancel_rx) => {
                            CANCEL_MIRROR_WAKEUPS.fetch_add(1, Ordering::Relaxed);
                            eff_c_rel.store(true, Ordering::SeqCst);
                            let _ = eff_cancel_tx.send(true);
                        }
                    }
                });
                tokio::spawn(async move {
                    let out = exec_c
                        .execute_node(NodeExecutionRequest {
                            parent_task_id: tid_c,
                            node: n_clone,
                            attempt: new_attempt,
                            base_cwd: bcwd,
                            upstream_md,
                            prev_summary,
                            directives_md: dirs_c,
                            parent_context: pctx_c,
                            cancel: eff_cancel,
                            cancel_rx: eff_cancel_rx,
                        })
                        .await;
                    let _ = done_tx.send(());
                    let _ = tx_c.send(out);
                });
            }
        }

        if !delivered_steer_ids.is_empty() {
            state
                .store
                .consume_steer_ids(&delivered_steer_ids)
                .await
                .ok();
        }

        // Completion check over current active spec and runtime rows.
        if rows_dirty {
            rows = state.store.list_workflow_nodes(task_id).await;
        }
        let rows_now = &rows;
        let all_nodes_terminal =
            !spec.nodes.is_empty() && spec.nodes.iter().all(|n| row_is_terminal(rows_now, &n.id));
        let has_open_now = !open_parent_gates.is_empty() || created_open_gate;
        let mut facts = workstation_domain::WorkflowFacts {
            active_executing_nodes: running.len(),
            open_gate_count: if has_open_now { 1 } else { 0 },
            loop_running: true,
            ..Default::default()
        };
        for n in &spec.nodes {
            let st_str = rows_now
                .iter()
                .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()))
                .and_then(|r| r.get("status").and_then(Value::as_str))
                .unwrap_or("pending");
            facts.node_states.insert(
                n.id.clone(),
                workstation_domain::NodeRunState::from_status(st_str),
            );
        }
        let derived_status = workstation_domain::derive_workflow_status(&facts);
        if all_nodes_terminal && derived_status == workstation_domain::TaskStatus::Done {
            sync_plan(&state.store, task_id, spec, rows_now).await;
            let done_cnt = rows_now
                .iter()
                .filter(|r| r.get("status").and_then(Value::as_str) == Some("done"))
                .count();
            state
                .store
                .upsert_work_unit(
                    task_id,
                    &format!("wf_{}", task_id),
                    "工作流编排完成",
                    "done",
                )
                .await
                .ok();
            state
                .store
                .patch_task(
                    task_id,
                    json!({ "status": "done", "activeRunId": Value::Null }),
                )
                .await
                .ok();
            let summary = format!(
                "工作流「{}」（图 v{}）已完成：{} 个节点完成，{} 个跳过",
                spec.name.clone().unwrap_or_default(),
                spec.graph_version,
                done_cnt,
                spec.nodes.len().saturating_sub(done_cnt)
            );
            state
                .store
                .append_task_done(
                    task_id,
                    None,
                    workstation_protocol::TaskDonePayload::new(summary)
                        .with_graph_version(spec.graph_version),
                )
                .await
                .ok();
            state.hub.publish_push(
                "overview",
                json!({ "reason": workstation_protocol::event::TASK_DONE_KIND, "taskId": task_id }),
            );
            return Ok(());
        }

        tokio::select! {
            maybe_out = out_rx.recv() => {
                if let Some(out) = maybe_out {
                    pending_outcome = Some(out);
                }
            }
            _ = &mut notified => {}
            _ = crate::wait_for_true(&mut loop_cancel_rx) => {}
            _ = clock.sleep(WORKFLOW_LOOP_FALLBACK_INTERVAL) => {}
        }
    }
}

enum FailureOutcome {
    Handled,
    TerminateWorkflow(String),
}

async fn apply_node_failure_policy(
    state: &Arc<AppState>,
    task_id: &str,
    node: &WorkflowNodeSpec,
    attempt: i64,
    child_task_id: Option<&str>,
    summary: &str,
    infra_busy: bool,
) -> FailureOutcome {
    let auto_retry = node.auto_retry.unwrap_or(0).min(5) as i64;
    if auto_retry > 0 && attempt <= auto_retry {
        let msg = format!(
            "自动重试 {}/{}（上次未通过）：{}",
            attempt,
            auto_retry,
            truncate_chars(summary, 700)
        );
        state
            .store
            .upsert_workflow_node(
                task_id,
                &node.id,
                &node.title,
                &node.kind,
                "pending",
                child_task_id,
                &msg,
                None,
            )
            .await
            .ok();
        state.store.append_event(Some(task_id.to_string()), None, "workflow_node_auto_retry", json!({
            "nodeId": node.id, "failedAttempt": attempt, "autoRetryIndex": attempt, "maxAutoRetry": auto_retry, "summary": summary,
        })).await.ok();
        return FailureOutcome::Handled;
    }

    let policy = node
        .on_failure
        .as_deref()
        .unwrap_or(if node.optional.unwrap_or(false) {
            "skip"
        } else {
            "gate"
        });
    match policy {
        "skip" => {
            let label = if node.optional.unwrap_or(false) && node.on_failure.is_none() {
                format!("可选节点未通过已跳过: {}", summary)
            } else {
                format!("按失败策略跳过未通过节点: {}", summary)
            };
            state
                .store
                .upsert_workflow_node(
                    task_id,
                    &node.id,
                    &node.title,
                    &node.kind,
                    "skipped",
                    child_task_id,
                    &truncate_chars(&label, 1400),
                    None,
                )
                .await
                .ok();
            state.store.append_event(Some(task_id.to_string()), None, "workflow_node_skipped_by_policy", json!({ "nodeId": node.id, "attempt": attempt, "optional": node.optional.unwrap_or(false) })).await.ok();
            FailureOutcome::Handled
        }
        "fail" => FailureOutcome::TerminateWorkflow(format!(
            "节点「{}」未通过（onFailure=fail）：{}",
            node.title,
            truncate_chars(summary, 800)
        )),
        _ => {
            let title = if infra_busy {
                format!("节点「{}」因资源占用暂停", node.title)
            } else {
                format!("节点「{}」执行失败", node.title)
            };
            let choices = vec![
                GateChoice {
                    id: "retry_node".into(),
                    label: "重试此节点".into(),
                },
                GateChoice {
                    id: "skip_node".into(),
                    label: "人工跳过并继续下游".into(),
                },
                GateChoice {
                    id: "fail_workflow".into(),
                    label: "标记失败并终止工作流".into(),
                },
                GateChoice {
                    id: "abort".into(),
                    label: "取消整个工作流".into(),
                },
            ];
            // Persist waiting_gate before creating the open gate so any concurrent reader
            // observing the gate immediately sees the node in waiting_gate status.
            state
                .store
                .upsert_workflow_node(
                    task_id,
                    &node.id,
                    &node.title,
                    &node.kind,
                    "waiting_gate",
                    child_task_id,
                    summary,
                    None,
                )
                .await
                .ok();
            let created = state.store.create_gate(Some(task_id.to_string()), "workflow_node_failed", &title, summary, if infra_busy { "medium" } else { "high" },
                &json!({ "kind": "workflow_node_failed", "nodeId": node.id, "attempt": attempt }),
                choices, Some("retry_node".into()), json!({ "nodeId": node.id, "nodeAttempt": attempt }),
                Some(format!("wfnf:{}:{}:a{}", task_id, node.id, attempt))).await;
            if let Ok((g, _)) = created {
                state.hub.publish_push(
                    "overview",
                    json!({ "reason": "workflow_node_failed", "gateId": g.id, "taskId": task_id }),
                );
            }
            FailureOutcome::Handled
        }
    }
}

async fn finalize_workflow_failed(
    state: &Arc<AppState>,
    task_id: &str,
    spec: &WorkflowSpec,
    failed_node_id: &str,
    reason: &str,
    rt: &Arc<crate::supervisor::TaskRuntime>,
) {
    rt.set_cancel(true);
    let rows = state.store.list_workflow_nodes(task_id).await;
    for r in &rows {
        let nid = r.get("nodeId").and_then(Value::as_str).unwrap_or("");
        let st = r.get("status").and_then(Value::as_str).unwrap_or("");
        if nid.is_empty() || matches!(st, "done" | "skipped" | "removed") {
            continue;
        }
        let title = r.get("title").and_then(Value::as_str).unwrap_or(nid);
        let kind = r.get("kind").and_then(Value::as_str).unwrap_or("command");
        if nid == failed_node_id {
            state
                .store
                .upsert_workflow_node(
                    task_id,
                    nid,
                    title,
                    kind,
                    "failed",
                    None,
                    &truncate_chars(reason, 1400),
                    None,
                )
                .await
                .ok();
        } else {
            if st == "running"
                && let Some(cid) = r.get("childTaskId").and_then(Value::as_str)
            {
                state.supervisor.cancel_task(state, cid).await.ok();
            }
            state
                .store
                .upsert_workflow_node(
                    task_id,
                    nid,
                    title,
                    kind,
                    "skipped",
                    None,
                    &format!("因工作流失败终止而未执行：{}", truncate_chars(reason, 200)),
                    None,
                )
                .await
                .ok();
        }
    }
    state
        .store
        .cancel_open_workflow_gates(task_id, "工作流已失败终止")
        .await
        .ok();
    let summary = format!("工作流未通过终止：{}", reason);
    state
        .store
        .patch_task(
            task_id,
            json!({ "status": "failed", "activeRunId": Value::Null }),
        )
        .await
        .ok();
    state.store.append_event(Some(task_id.to_string()), None, "task_failed", json!({
        "summary": summary, "failedNodeId": failed_node_id, "graphVersion": spec.graph_version,
    })).await.ok();
    state.hub.publish_push(
        "overview",
        json!({ "reason": "task_failed", "taskId": task_id }),
    );
}

fn row_is_terminal(rows: &[Value], node_id: &str) -> bool {
    rows.iter()
        .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(node_id))
        .and_then(|r| r.get("status").and_then(Value::as_str))
        .map(|s| matches!(s, "done" | "skipped"))
        .unwrap_or(false)
}

async fn load_spec(state: &Arc<AppState>, task_id: &str) -> Option<WorkflowSpec> {
    state
        .store
        .get_workflow_spec(task_id)
        .await
        .and_then(|v| serde_json::from_value::<WorkflowSpec>(v).ok())
}

async fn sync_plan(
    store: &crate::store::Store,
    parent_id: &str,
    spec: &WorkflowSpec,
    rows: &[Value],
) {
    for n in &spec.nodes {
        let st = rows
            .iter()
            .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()))
            .and_then(|r| r.get("status").and_then(Value::as_str))
            .unwrap_or("pending");
        let mapped = match st {
            "done" | "skipped" => "done",
            "running" | "waiting_gate" => "running",
            _ => "pending",
        };
        store
            .upsert_work_unit(
                parent_id,
                &format!("wfnode_{}", n.id),
                &format!("{} [{}]", n.title, node_kind_label(&n.kind)),
                mapped,
            )
            .await
            .ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervisor::test_support::{create_test_task, make_test_state_with};

    #[test]
    fn resolve_node_cwd_confines_paths_inside_base_cwd() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("workspace");
        let sub = base.join("packages/api");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, base.join("escape_link")).unwrap();

        let base_str = base.to_string_lossy();
        let canon_base = std::fs::canonicalize(&base).unwrap();
        let canon_sub = std::fs::canonicalize(&sub).unwrap();

        assert_eq!(resolve_node_cwd(None, &base_str).unwrap(), canon_base);
        assert_eq!(
            resolve_node_cwd(Some("packages/api"), &base_str).unwrap(),
            canon_sub
        );
        assert_eq!(
            resolve_node_cwd(Some(sub.to_str().unwrap()), &base_str).unwrap(),
            canon_sub
        );

        assert!(resolve_node_cwd(Some("../outside"), &base_str).is_err());
        assert!(resolve_node_cwd(Some("/"), &base_str).is_err());
        assert!(resolve_node_cwd(Some(outside.to_str().unwrap()), &base_str).is_err());

        #[cfg(unix)]
        assert!(resolve_node_cwd(Some("escape_link"), &base_str).is_err());
    }

    type ScriptedFn = Box<dyn Fn(NodeExecutionRequest) -> NodeExecutionFuture + Send + Sync>;

    struct FakeNodeExecutor {
        handler: ScriptedFn,
    }

    impl FakeNodeExecutor {
        fn new<F>(f: F) -> Arc<Self>
        where
            F: Fn(NodeExecutionRequest) -> NodeExecutionFuture + Send + Sync + 'static,
        {
            Arc::new(Self {
                handler: Box::new(f),
            })
        }
    }

    impl WorkflowNodeExecutor for FakeNodeExecutor {
        fn execute_node(self: Arc<Self>, req: NodeExecutionRequest) -> NodeExecutionFuture {
            (self.handler)(req)
        }
    }

    fn make_node(id: &str, depends_on: Vec<&str>) -> WorkflowNodeSpec {
        WorkflowNodeSpec {
            id: id.into(),
            title: format!("Node {}", id),
            kind: "command".into(),
            goal: None,
            cwd: None,
            driver_kind: None,
            isolation_mode: None,
            verify_commands: Vec::new(),
            command: Some("echo noop".into()),
            mobile: None,
            depends_on: depends_on.into_iter().map(String::from).collect(),
            optional: None,
            timeout_sec: None,
            autonomy_profile: None,
            protected_paths: Vec::new(),
            locked: None,
            origin: None,
            notes: None,
            auto_retry: None,
            on_failure: None,
        }
    }

    async fn setup_workflow(
        nodes: Vec<WorkflowNodeSpec>,
    ) -> (
        tempfile::TempDir,
        Arc<AppState>,
        String,
        Arc<crate::supervisor::TaskRuntime>,
        PreparedWorkspace,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let supervisor = Arc::new(Supervisor::new(dir.path().to_path_buf(), None));
        let state = make_test_state_with(dir.path(), supervisor.clone()).await;
        let task = create_test_task(&state, "workflow", &ws_dir, "omp-rpc").await;

        let spec = WorkflowSpec {
            name: Some("unit-test-dag".into()),
            max_parallel: Some(2),
            nodes,
            graph_version: 1,
        };
        state
            .store
            .set_task_workflow_spec(&task.id, &serde_json::to_string(&spec).unwrap())
            .await
            .unwrap();

        let rt = supervisor.get_or_create_rt(&task.id).await;
        let ws = PreparedWorkspace {
            workspace_mode: "in_place".into(),
            effective_cwd: ws_dir.to_string_lossy().into_owned(),
            pool_slot_id: None,
            worktree_repo_root: None,
            worktree_path: None,
            writer_scope: "in_place".into(),
            lease_holder: task.id.clone(),
            family_shared: false,
        };
        (dir, state, task.id, rt, ws)
    }

    #[tokio::test]
    async fn run_workflow_loop_executes_topological_dag_with_fake_executor() {
        let nodes = vec![make_node("a", vec![]), make_node("b", vec!["a"])];
        let (_dir, state, task_id, rt, ws) = setup_workflow(nodes).await;

        let order = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
        let order_c = order.clone();
        let exec = FakeNodeExecutor::new(move |req| {
            let order_c = order_c.clone();
            Box::pin(async move {
                order_c.lock().push(req.node.id.clone());
                NodeOutcome {
                    node_id: req.node.id,
                    attempt: req.attempt,
                    ok: true,
                    cancelled: false,
                    infra_busy: false,
                    summary: "ok".into(),
                    child_task_id: None,
                }
            })
        });

        run_workflow_loop(&state.supervisor, &state, &task_id, &rt, &ws, None, exec)
            .await
            .unwrap();

        assert_eq!(*order.lock(), vec!["a".to_string(), "b".to_string()]);
        let task = state.store.get_task(&task_id).await.unwrap().unwrap();
        assert_eq!(task.status, "done");
    }

    #[tokio::test]
    async fn run_workflow_loop_auto_retry_retries_and_succeeds() {
        let mut a = make_node("a", vec![]);
        a.auto_retry = Some(1);
        let b = make_node("b", vec!["a"]);
        let (_dir, state, task_id, rt, ws) = setup_workflow(vec![a, b]).await;

        let attempts = Arc::new(parking_lot::Mutex::new(Vec::<(String, i64)>::new()));
        let attempts_c = attempts.clone();
        let exec = FakeNodeExecutor::new(move |req| {
            let attempts_c = attempts_c.clone();
            Box::pin(async move {
                attempts_c.lock().push((req.node.id.clone(), req.attempt));
                let ok = !(req.node.id == "a" && req.attempt == 1);
                NodeOutcome {
                    node_id: req.node.id,
                    attempt: req.attempt,
                    ok,
                    cancelled: false,
                    infra_busy: false,
                    summary: if ok { "passed".into() } else { "flaky".into() },
                    child_task_id: None,
                }
            })
        });

        run_workflow_loop(&state.supervisor, &state, &task_id, &rt, &ws, None, exec)
            .await
            .unwrap();

        assert_eq!(
            *attempts.lock(),
            vec![("a".into(), 1), ("a".into(), 2), ("b".into(), 1)]
        );
        let task = state.store.get_task(&task_id).await.unwrap().unwrap();
        assert_eq!(task.status, "done");
    }

    #[tokio::test]
    async fn run_workflow_loop_on_failure_skip_continues_downstream() {
        let mut a = make_node("a", vec![]);
        a.on_failure = Some("skip".into());
        let b = make_node("b", vec!["a"]);
        let (_dir, state, task_id, rt, ws) = setup_workflow(vec![a, b]).await;

        let exec = FakeNodeExecutor::new(move |req| {
            Box::pin(async move {
                let ok = req.node.id != "a";
                NodeOutcome {
                    node_id: req.node.id,
                    attempt: req.attempt,
                    ok,
                    cancelled: false,
                    infra_busy: false,
                    summary: if ok { "ok".into() } else { "failed a".into() },
                    child_task_id: None,
                }
            })
        });

        run_workflow_loop(&state.supervisor, &state, &task_id, &rt, &ws, None, exec)
            .await
            .unwrap();

        let rows = state.store.list_workflow_nodes(&task_id).await;
        let status_of = |id: &str| {
            rows.iter()
                .find(|r| r.get("nodeId").and_then(Value::as_str) == Some(id))
                .and_then(|r| r.get("status").and_then(Value::as_str))
                .unwrap_or("")
                .to_string()
        };
        assert_eq!(status_of("a"), "skipped");
        assert_eq!(status_of("b"), "done");
        let task = state.store.get_task(&task_id).await.unwrap().unwrap();
        assert_eq!(task.status, "done");
    }

    #[tokio::test]
    async fn run_workflow_loop_on_failure_fail_terminates_workflow() {
        let mut a = make_node("a", vec![]);
        a.on_failure = Some("fail".into());
        let b = make_node("b", vec!["a"]);
        let (_dir, state, task_id, rt, ws) = setup_workflow(vec![a, b]).await;

        let ran_b = Arc::new(AtomicBool::new(false));
        let ran_b_c = ran_b.clone();
        let exec = FakeNodeExecutor::new(move |req| {
            let ran_b_c = ran_b_c.clone();
            Box::pin(async move {
                if req.node.id == "b" {
                    ran_b_c.store(true, Ordering::SeqCst);
                }
                NodeOutcome {
                    node_id: req.node.id,
                    attempt: req.attempt,
                    ok: false,
                    cancelled: false,
                    infra_busy: false,
                    summary: "hard failure".into(),
                    child_task_id: None,
                }
            })
        });

        run_workflow_loop(&state.supervisor, &state, &task_id, &rt, &ws, None, exec)
            .await
            .unwrap();

        assert!(!ran_b.load(Ordering::SeqCst));
        let task = state.store.get_task(&task_id).await.unwrap().unwrap();
        assert_eq!(task.status, "failed");
    }

    async fn wait_for_overview_reason(
        push_rx: &mut tokio::sync::broadcast::Receiver<(String, Value)>,
        task_id: &str,
        reason: &str,
    ) {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                match push_rx.recv().await {
                    Ok((ch, data))
                        if ch == "overview"
                            && data.get("reason").and_then(Value::as_str) == Some(reason)
                            && data.get("taskId").and_then(Value::as_str) == Some(task_id) =>
                    {
                        return;
                    }
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        panic!("hub push channel closed while waiting for {reason}");
                    }
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for overview push reason={reason}"));
    }

    #[tokio::test]
    async fn run_workflow_loop_on_failure_gate_opens_gate_and_waits() {
        let mut a = make_node("a", vec![]);
        a.on_failure = Some("gate".into());
        let (_dir, state, task_id, rt, ws) = setup_workflow(vec![a]).await;
        let mut push_rx = state.hub.push_tx.subscribe();

        let exec = FakeNodeExecutor::new(move |req| {
            Box::pin(async move {
                NodeOutcome {
                    node_id: req.node.id,
                    attempt: req.attempt,
                    ok: false,
                    cancelled: false,
                    infra_busy: false,
                    summary: "needs human decision".into(),
                    child_task_id: None,
                }
            })
        });

        let st_c = state.clone();
        let tid_c = task_id.clone();
        let rt_c = rt.clone();
        let ws_c = ws.clone();
        let loop_handle = tokio::spawn(async move {
            run_workflow_loop(&st_c.supervisor, &st_c, &tid_c, &rt_c, &ws_c, None, exec).await
        });

        // Wait for the event-driven overview push emitted once the gate is opened.
        wait_for_overview_reason(&mut push_rx, &task_id, "workflow_node_failed").await;

        let gates = state
            .store
            .list_gates(Some("open".into()), Some(task_id.clone()), 10)
            .await
            .unwrap();
        let gate = gates
            .into_iter()
            .find(|g| g.kind == "workflow_node_failed")
            .expect("expected open workflow_node_failed gate");
        assert_eq!(gate.kind, "workflow_node_failed");

        let rows = state.store.list_workflow_nodes(&task_id).await;
        let a_status = rows
            .iter()
            .find(|r| r.get("nodeId").and_then(Value::as_str) == Some("a"))
            .and_then(|r| r.get("status").and_then(Value::as_str))
            .unwrap_or("");
        assert_eq!(a_status, "waiting_gate");

        // Cancel workflow so the loop exits cleanly via event-driven wakeup.
        rt.flags.cancel_requested.store(true, Ordering::SeqCst);
        rt.set_cancel(true);
        rt.wf_notify.notify_waiters();
        tokio::time::timeout(std::time::Duration::from_secs(10), loop_handle)
            .await
            .expect("timed out waiting for workflow loop to exit after cancel")
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn run_workflow_loop_approval_gate_sets_waiting_gate_before_gate_visible() {
        let mut ap = make_node("ap", vec![]);
        ap.kind = "gate".into();
        ap.command = None;
        let (_dir, state, task_id, rt, ws) = setup_workflow(vec![ap]).await;
        let mut push_rx = state.hub.push_tx.subscribe();

        let exec = FakeNodeExecutor::new(move |req| {
            Box::pin(async move {
                panic!(
                    "approval gate node {} should not invoke executor",
                    req.node.id
                );
            })
        });

        let st_c = state.clone();
        let tid_c = task_id.clone();
        let rt_c = rt.clone();
        let ws_c = ws.clone();
        let loop_handle = tokio::spawn(async move {
            run_workflow_loop(&st_c.supervisor, &st_c, &tid_c, &rt_c, &ws_c, None, exec).await
        });

        wait_for_overview_reason(&mut push_rx, &task_id, "workflow_approval_gate").await;

        let gates = state
            .store
            .list_gates(Some("open".into()), Some(task_id.clone()), 10)
            .await
            .unwrap();
        assert!(
            gates.iter().any(|g| g.kind == "workflow_approval"),
            "expected open workflow_approval gate"
        );

        let rows = state.store.list_workflow_nodes(&task_id).await;
        let ap_status = rows
            .iter()
            .find(|r| r.get("nodeId").and_then(Value::as_str) == Some("ap"))
            .and_then(|r| r.get("status").and_then(Value::as_str))
            .unwrap_or("");
        assert_eq!(ap_status, "waiting_gate");

        rt.flags.cancel_requested.store(true, Ordering::SeqCst);
        rt.set_cancel(true);
        rt.wf_notify.notify_waiters();
        tokio::time::timeout(std::time::Duration::from_secs(10), loop_handle)
            .await
            .expect("timed out waiting for workflow loop to exit after cancel")
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn run_workflow_loop_cancellation_propagates_to_executor() {
        let nodes = vec![make_node("a", vec![])];
        let (_dir, state, task_id, rt, ws) = setup_workflow(nodes).await;

        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let started_slot = Arc::new(parking_lot::Mutex::new(Some(started_tx)));
        let (cancelled_tx, cancelled_rx) = tokio::sync::oneshot::channel::<()>();
        let cancelled_slot = Arc::new(parking_lot::Mutex::new(Some(cancelled_tx)));
        let observed_cancel = Arc::new(AtomicBool::new(false));
        let observed_cancel_c = observed_cancel.clone();

        let exec = FakeNodeExecutor::new(move |mut req| {
            let slot = started_slot.clone();
            let cancel_done_slot = cancelled_slot.clone();
            let observed = observed_cancel_c.clone();
            Box::pin(async move {
                if let Some(tx) = slot.lock().take() {
                    let _ = tx.send(());
                }
                crate::wait_for_true(&mut req.cancel_rx).await;
                observed.store(req.cancel.load(Ordering::SeqCst), Ordering::SeqCst);
                if let Some(tx) = cancel_done_slot.lock().take() {
                    let _ = tx.send(());
                }
                NodeOutcome {
                    node_id: req.node.id,
                    attempt: req.attempt,
                    ok: false,
                    cancelled: true,
                    infra_busy: false,
                    summary: "cancelled".into(),
                    child_task_id: None,
                }
            })
        });

        let st_c = state.clone();
        let tid_c = task_id.clone();
        let rt_c = rt.clone();
        let ws_c = ws.clone();
        let loop_handle = tokio::spawn(async move {
            run_workflow_loop(&st_c.supervisor, &st_c, &tid_c, &rt_c, &ws_c, None, exec).await
        });

        tokio::time::timeout(std::time::Duration::from_secs(10), started_rx)
            .await
            .expect("timed out waiting for node executor to start")
            .unwrap();
        rt.flags.cancel_requested.store(true, Ordering::SeqCst);
        rt.set_cancel(true);
        rt.wf_notify.notify_waiters();

        tokio::time::timeout(std::time::Duration::from_secs(10), loop_handle)
            .await
            .expect("timed out waiting for workflow loop to cancel")
            .unwrap()
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), cancelled_rx)
            .await
            .expect("timed out waiting for executor to observe cancellation")
            .unwrap();
        assert!(observed_cancel.load(Ordering::SeqCst));
        let task = state.store.get_task(&task_id).await.unwrap().unwrap();
        assert_eq!(task.status, "cancelled");
    }
}
