//! Declarative multi-node DAG workflow engine.
//! Runs as a dedicated Supervisor loop branch for mode="workflow": the parent task orchestrates
//! child agent tasks (with isolated workspaces & existing self-repair loops), shell command nodes
//! and mobile verification nodes in topological order with bounded parallelism.

use crate::mobile::{self, MobileVerifySpec};
use crate::supervisor::Supervisor;
use crate::AppState;
use std::sync::atomic::Ordering;
use crate::types::{truncate_chars, LaunchRequest};
use crate::verify;
use serde::{Deserialize, Serialize};
use schemars::JsonSchema;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowNodeSpec {
    pub id: String,
    pub title: String,
    pub kind: String, // agent | command | mobile
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub driver_kind: Option<String>,
    #[serde(default)]
    pub isolation_mode: Option<String>,
    #[serde(default)]
    pub verify_commands: Vec<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub mobile: Option<MobileVerifySpec>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub optional: Option<bool>,
    #[serde(default)]
    pub timeout_sec: Option<u64>,
    #[serde(default)]
    pub autonomy_profile: Option<String>,
    #[serde(default)]
    pub protected_paths: Vec<String>,
    #[serde(default)]
    pub locked: Option<bool>,
    #[serde(default)]
    pub origin: Option<String>,
}

pub fn default_graph_version() -> i64 { 1 }

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowSpec {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub max_parallel: Option<usize>,
    #[serde(default = "default_graph_version")]
    pub graph_version: i64,
    pub nodes: Vec<WorkflowNodeSpec>,
}

pub fn builtin_workflow(goal: &str, _cwd: &str, mobile: Option<MobileVerifySpec>) -> WorkflowSpec {
    builtin_workflow_with_verify(goal, mobile, &[])
}

pub fn builtin_workflow_with_verify(goal: &str, mobile: Option<MobileVerifySpec>, verify_commands: &[String]) -> WorkflowSpec {
    let mut nodes = vec![WorkflowNodeSpec {
        id: "impl".into(),
        title: "理解与代码实现（含单元自修复）".into(),
        kind: "agent".into(),
        goal: Some(goal.to_string()),
        cwd: None,
        driver_kind: None, isolation_mode: None, verify_commands: Vec::new(),
        command: None, mobile: None, depends_on: Vec::new(), optional: None, timeout_sec: Some(45 * 60),
        autonomy_profile: None, protected_paths: Vec::new(), locked: None, origin: Some("builtin".into()),
    }];
    if let Some(mut ms) = mobile {
        if ms.platform.trim().is_empty() { ms.platform = "ios".into(); }
        nodes.push(WorkflowNodeSpec {
            id: "mobile_verify".into(),
            title: "移动端构建安装与 UI 自动化验收".into(),
            kind: "mobile".into(),
            goal: None, cwd: None,
            driver_kind: None, isolation_mode: None, verify_commands: verify_commands.to_vec(),
            command: None, mobile: Some(ms), depends_on: vec!["impl".into()], optional: None, timeout_sec: Some(30 * 60),
            autonomy_profile: None, protected_paths: Vec::new(), locked: None, origin: Some("builtin".into()),
        });
    } else {
        nodes.push(WorkflowNodeSpec {
            id: "check".into(),
            title: "独立命令复验".into(),
            kind: "command".into(),
            goal: None, cwd: None,
            driver_kind: None, isolation_mode: None, verify_commands: verify_commands.to_vec(),
            command: None, mobile: None, depends_on: vec!["impl".into()], optional: None, timeout_sec: Some(15 * 60),
            autonomy_profile: None, protected_paths: Vec::new(), locked: None, origin: Some("builtin".into()),
        });
    }
    WorkflowSpec { name: Some("内置双阶段交付工作流".into()), max_parallel: Some(3), graph_version: 1, nodes }
}

pub fn validate_dag(spec: &WorkflowSpec) -> Result<(), String> {
    if spec.nodes.is_empty() { return Err("workflowSpec.nodes 不能为空".into()); }
    if spec.nodes.len() > 64 { return Err("单个工作流最多 64 个节点".into()); }
    let mut ids = HashSet::new();
    for n in &spec.nodes {
        if n.id.trim().is_empty() { return Err("节点 id 不能为空".into()); }
        if !ids.insert(n.id.clone()) { return Err(format!("重复节点 id: {}", n.id)); }
        if !matches!(n.kind.as_str(), "agent" | "command" | "mobile") { return Err(format!("节点 {} kind 必须是 agent/command/mobile", n.id)); }
    }
    for n in &spec.nodes {
        for d in &n.depends_on {
            if !ids.contains(d) { return Err(format!("节点 {} 依赖了不存在的节点 {}", n.id, d)); }
            if d == &n.id { return Err(format!("节点 {} 不能依赖自身", n.id)); }
        }
    }
    // Kahn topological check
    let mut indeg: HashMap<&str, usize> = HashMap::new();
    for n in &spec.nodes {
        let uniq: HashSet<&str> = n.depends_on.iter().map(|s| s.as_str()).collect();
        indeg.insert(n.id.as_str(), uniq.len());
    }
    let mut q: VecDeque<&str> = indeg.iter().filter(|(_, d)| **d == 0).map(|(k, _)| *k).collect();
    let mut seen = 0;
    while let Some(cur) = q.pop_front() {
        seen += 1;
        for n in &spec.nodes {
            if n.depends_on.iter().any(|d| d == cur) {
                if let Some(e) = indeg.get_mut(n.id.as_str()) {
                    *e -= 1;
                    if *e == 0 { q.push_back(n.id.as_str()); }
                }
            }
        }
    }
    if seen != spec.nodes.len() { return Err("工作流 DAG 存在循环依赖，请调整 dependsOn".into()); }
    Ok(())
}

pub fn topo_layers(spec: &WorkflowSpec) -> Vec<Vec<String>> {
    let mut remaining: Vec<&WorkflowNodeSpec> = spec.nodes.iter().collect();
    let mut done: HashSet<String> = HashSet::new();
    let mut layers = Vec::new();
    while !remaining.is_empty() {
        let (ready, next): (Vec<&WorkflowNodeSpec>, Vec<&WorkflowNodeSpec>) = remaining.into_iter().partition(|n| {
            n.depends_on.iter().all(|d| done.contains(d) || !spec.nodes.iter().any(|m| &m.id == d))
        });
        if ready.is_empty() { break; }
        let ids: Vec<String> = ready.iter().map(|n| n.id.clone()).collect();
        for id in &ids { done.insert(id.clone()); }
        layers.push(ids);
        remaining = next;
    }
    layers
}

pub fn merge_workflow_nodes(spec: &WorkflowSpec, runtime_rows: &[Value]) -> Vec<Value> {
    let mut merged = Vec::new();
    for n in &spec.nodes {
        let row = runtime_rows.iter().find(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()));
        let kind_label = match n.kind.as_str() { "agent" => "智能体实现", "command" => "命令验证", "mobile" => "移动端验收", _ => "节点" };
        merged.push(json!({
            "nodeId": n.id, "id": n.id, "title": n.title, "kind": n.kind, "kindLabel": kind_label,
            "status": row.and_then(|r| r.get("status").and_then(Value::as_str)).unwrap_or("pending"),
            "childTaskId": row.and_then(|r| r.get("childTaskId").cloned()).unwrap_or(Value::Null),
            "attempt": row.and_then(|r| r.get("attempt").and_then(Value::as_i64)).unwrap_or(0),
            "summary": row.and_then(|r| r.get("summary").and_then(Value::as_str)).unwrap_or(""),
            "updatedAt": row.and_then(|r| r.get("updatedAt").and_then(Value::as_i64)).unwrap_or(0),
            "dependsOn": n.depends_on, "goal": n.goal, "command": n.command, "cwd": n.cwd,
            "verifyCommands": n.verify_commands, "optional": n.optional.unwrap_or(false),
            "timeoutSec": n.timeout_sec, "locked": n.locked.unwrap_or(false), "origin": n.origin,
        }));
    }
    merged
}

pub fn downstream_closure(spec: &WorkflowSpec, start: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut queue = VecDeque::new();
    queue.push_back(start.to_string());
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(start.to_string());
    while let Some(cur) = queue.pop_front() {
        for n in &spec.nodes {
            if n.depends_on.iter().any(|d| d == &cur) && seen.insert(n.id.clone()) {
                out.push(n.id.clone());
                queue.push_back(n.id.clone());
            }
        }
    }
    out
}

use std::sync::atomic::AtomicBool;
use std::time::Duration;
use crate::types::GateChoice;
use crate::workspace::PreparedWorkspace;

struct NodeOutcome {
    node_id: String,
    attempt: i64,
    ok: bool,
    cancelled: bool,
    infra_busy: bool,
    summary: String,
    child_task_id: Option<String>,
}

#[derive(Clone)]
struct ParentContext {
    verify_commands: Vec<String>,
    protected_paths: Vec<String>,
    autonomy_profile: String,
    driver_kind: String,
    max_attempts: i64,
    mobile: Option<MobileVerifySpec>,
}

fn node_kind_label(kind: &str) -> &'static str {
    match kind { "agent" => "智能体实现", "command" => "命令验证", "mobile" => "移动端验收", _ => "节点" }
}

fn resolve_node_cwd(node_cwd: Option<&str>, base_cwd: &str) -> PathBuf {
    let raw = node_cwd.map(str::trim).filter(|s| !s.is_empty());
    let p = match raw {
        Some(c) => {
            let pb = PathBuf::from(c);
            if pb.is_absolute() { pb } else { PathBuf::from(base_cwd).join(pb) }
        }
        None => PathBuf::from(base_cwd),
    };
    std::fs::canonicalize(&p).unwrap_or(p)
}

fn union_strings(a: &[String], b: &[String]) -> Vec<String> {
    let mut out = a.to_vec();
    for x in b {
        if !x.trim().is_empty() && !out.contains(x) { out.push(x.clone()); }
    }
    out
}

fn execute_node(
    state: &Arc<AppState>,
    parent_task_id: &str,
    node: &WorkflowNodeSpec,
    attempt: i64,
    base_cwd: &str,
    upstream_md: &str,
    prev_summary: &str,
    directives_md: &str,
    pctx: &ParentContext,
    cancel: Arc<AtomicBool>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = NodeOutcome> + Send>> {
    let state_c = state.clone();
    let p_id = parent_task_id.to_string();
    let n = node.clone();
    let bcwd = base_cwd.to_string();
    let up = upstream_md.to_string();
    let prev = prev_summary.to_string();
    let dirs = directives_md.to_string();
    let pc = pctx.clone();
    Box::pin(async move { execute_node_inner(state_c, p_id, n, attempt, bcwd, up, prev, dirs, pc, cancel).await })
}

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
) -> NodeOutcome {
    let cwd_pb = resolve_node_cwd(node.cwd.as_deref(), &base_cwd);
    let effective_cwd = cwd_pb.to_string_lossy().into_owned();
    let timeout_secs = node.timeout_sec.unwrap_or(45 * 60).clamp(10, 4 * 60 * 60);
    let timeout_ms = timeout_secs * 1000;

    match node.kind.as_str() {
        "agent" => {
            let verify_commands = if !node.verify_commands.is_empty() { node.verify_commands.clone() } else { pctx.verify_commands.clone() };
            let mut protected_paths = union_strings(&pctx.protected_paths, &node.protected_paths);
            for sp in verify::extract_script_protected_paths(&verify_commands, &cwd_pb) {
                if !protected_paths.contains(&sp) { protected_paths.push(sp); }
            }
            let mut base_goal = if node.goal.as_deref().unwrap_or("").trim().is_empty() {
                format!("完成工作流节点「{}」\n\n请基于当前工作区最新代码状态推进实现并完成交付。", node.title)
            } else {
                node.goal.clone().unwrap()
            };
            if attempt > 1 && !prev_summary.trim().is_empty() {
                base_goal.push_str(&format!("\n\n## 上一轮本节点尝试未通过原因（请务必分析并避免重蹈覆辙）\n{}", truncate_chars(&prev_summary, 2500)));
            }
            if !upstream_md.trim().is_empty() {
                base_goal.push_str(&format!("\n\n## 上游节点交付摘要（已验证结论，避免重复摸索）\n{}", truncate_chars(&upstream_md, 7000)));
            }
            if !directives_md.trim().is_empty() {
                base_goal.push_str(&format!("\n\n## 用户在编排过程中的补充指令（优先参考）\n{}", truncate_chars(&directives_md, 3000)));
            }
            base_goal.push_str("\n\n(注：你是父工作流的子任务节点，与同一集成工作区的上下游节点共享代码成果；只负责本节点职责并通过独立验收。)");

            let driver_kind = node.driver_kind.clone().or(Some(pctx.driver_kind.clone())).filter(|s| !s.trim().is_empty());
            let iso = node.isolation_mode.clone().unwrap_or_else(|| "in-place".into());
            let req = LaunchRequest {
                goal: base_goal,
                title: Some(format!("{} · {}", node.title, parent_task_id)),
                mode: Some("autonomy".into()),
                cwd: Some(effective_cwd.clone()),
                driver_kind: driver_kind.clone(),
                isolation_mode: Some(iso),
                autonomy_profile: node.autonomy_profile.clone().or(Some(pctx.autonomy_profile.clone())),
                verify_commands: verify_commands.clone(),
                protected_paths,
                acceptance_contract: None,
                budget_usd: None,
                max_attempts: Some(pctx.max_attempts.clamp(1, 50)),
                idempotency_key: Some(format!("wf:{}:{}:a{}", parent_task_id, node.id, attempt)),
                auto_start: false, parent_task_id: Some(parent_task_id.clone()), pool_slot_id: None,
                driver_command: None, mobile: None, workflow_spec: None,
            };
            let (child, _) = match state.store.create_task(&req, "autonomy").await {
                Ok(v) => v,
                Err(e) => return NodeOutcome { node_id: node.id.clone(), attempt, ok: false, cancelled: false, infra_busy: false, summary: format!("创建子任务失败: {}", e.message), child_task_id: None },
            };
            let child_id = child.id.clone();

            // Propagate per-task driver command override (e.g. fake omp in tests or custom binary) from parent to child.
            {
                let mut extra = state.supervisor.driver_env_extra.lock().unwrap();
                if let Some(dc) = extra.get(&format!("__task_driver:{}", parent_task_id)).cloned() {
                    extra.insert(format!("__task_driver:{}", child_id), dc);
                }
                if let Some(ac) = extra.get(&format!("__task_acp:{}", parent_task_id)).cloned() {
                    extra.insert(format!("__task_acp:{}", child_id), ac);
                }
            }

            state.store.upsert_workflow_node(&parent_task_id, &node.id, &node.title, &node.kind, "running", Some(&child_id), "子任务已启动", Some(attempt)).await.ok();
            state.hub.publish_push("overview", json!({ "reason": "workflow_child_started", "taskId": parent_task_id, "childTaskId": child_id, "nodeId": node.id }));

            if state.supervisor.spawn_loop(state.clone(), &child_id, None).await.is_err() {
                return NodeOutcome { node_id: node.id.clone(), attempt, ok: false, cancelled: false, infra_busy: true, summary: "启动子任务闭环失败".into(), child_task_id: Some(child_id) };
            }

            let mut active_elapsed_ms: i64 = 0;
            let tick_ms: i64 = 400;
            loop {
                tokio::time::sleep(Duration::from_millis(tick_ms as u64)).await;
                if cancel.load(Ordering::SeqCst) {
                    state.supervisor.cancel_task(&state, &child_id).await.ok();
                    return NodeOutcome { node_id: node.id.clone(), attempt, ok: false, cancelled: true, infra_busy: false, summary: "节点已随工作流取消而终止".into(), child_task_id: Some(child_id) };
                }
                let t = match state.store.get_task(&child_id).await { Ok(Some(t)) => t, _ => continue };
                let is_hold = matches!(t.status.as_str(), "waiting_gate" | "budget_exhausted" | "stagnated" | "paused");
                if !is_hold { active_elapsed_ms += tick_ms; }

                if t.status == "done" {
                    let runs = state.store.recent_runs(&child_id, 3).await.unwrap_or_default();
                    let ver = runs.first().map(|r| r.summary.clone()).unwrap_or_default();
                    let last_msg = state.store.last_agent_message(&child_id).await.unwrap_or_else(|| t.title.clone());
                    let summary = format!("子任务 {} 完成（{} 轮，验收：{}）。产出：{}", child_id, t.attempt, truncate_chars(&ver, 400), truncate_chars(&last_msg, 1200));
                    return NodeOutcome { node_id: node.id.clone(), attempt, ok: true, cancelled: false, infra_busy: false, summary: truncate_chars(&summary, 1400), child_task_id: Some(child_id) };
                }
                if matches!(t.status.as_str(), "failed" | "cancelled") {
                    let runs = state.store.recent_runs(&child_id, 2).await.unwrap_or_default();
                    let ver = runs.iter().find(|r| !r.summary.is_empty()).map(|r| r.summary.clone()).unwrap_or_default();
                    let summary = format!("子任务 {} 结束于状态 {}（尝试 {} 轮）：{} {}", child_id, t.status, t.attempt, truncate_chars(&ver, 700), truncate_chars(&t.failure_sig, 80));
                    return NodeOutcome { node_id: node.id.clone(), attempt, ok: false, cancelled: false, infra_busy: false, summary: truncate_chars(&summary, 1400), child_task_id: Some(child_id) };
                }
                if active_elapsed_ms > timeout_ms as i64 {
                    state.supervisor.cancel_task(&state, &child_id).await.ok();
                    return NodeOutcome { node_id: node.id.clone(), attempt, ok: false, cancelled: false, infra_busy: false, summary: format!("子任务有效执行超时（{}秒，不含人工门禁挂起时长），已自动取消", timeout_secs), child_task_id: Some(child_id) };
                }
            }
        }
        "command" => {
            let cmds: Vec<String> = if let Some(c) = node.command.as_deref().filter(|s| !s.trim().is_empty()) {
                vec![c.to_string()]
            } else if !node.verify_commands.is_empty() {
                node.verify_commands.clone()
            } else if !pctx.verify_commands.is_empty() {
                pctx.verify_commands.clone()
            } else {
                verify::detect_verify_commands(&cwd_pb)
            };
            if cmds.is_empty() {
                return NodeOutcome { node_id: node.id.clone(), attempt, ok: false, cancelled: false, infra_busy: false, summary: "命令节点未配置命令（节点 command / verifyCommands / 父级验收命令均为空且未探测到默认命令），拒绝默认放行；请编辑节点命令后重跑或人工跳过".into(), child_task_id: None };
            }
            let mut prot = union_strings(&pctx.protected_paths, &node.protected_paths);
            for sp in verify::extract_script_protected_paths(&cmds, &cwd_pb) {
                if !prot.contains(&sp) { prot.push(sp); }
            }
            let snap = verify::snapshot_protected(&cwd_pb, &prot);
            let res = verify::execute_verification_with_cancel(&cmds, &cwd_pb, &snap, timeout_ms, Some(cancel)).await;
            let ok = res.status == "passed";
            let cancelled = res.status == "cancelled";
            NodeOutcome { node_id: node.id.clone(), attempt, ok, cancelled, infra_busy: false, summary: truncate_chars(&res.summary, 1400), child_task_id: None }
        }
        "mobile" => {
            let mut ms = node.mobile.clone().or(pctx.mobile.clone()).unwrap_or_default();
            if ms.platform.trim().is_empty() { ms.platform = "ios".into(); }
            let res = mobile::run_mobile_verify(&state.store, &parent_task_id, &cwd_pb, &ms).await;
            NodeOutcome { node_id: node.id.clone(), attempt, ok: res.passed, cancelled: false, infra_busy: res.status == "infra_busy", summary: truncate_chars(&res.summary, 1400), child_task_id: None }
        }
        _ => NodeOutcome { node_id: node.id.clone(), attempt, ok: false, cancelled: false, infra_busy: false, summary: format!("未知节点类型 {}", node.kind), child_task_id: None },
    }
}

struct RunningNode {
    target_cwd: String,
}

pub async fn run_workflow_loop(
    _sup: &Supervisor,
    state: &Arc<AppState>,
    task_id: &str,
    rt: &Arc<crate::supervisor::TaskRuntime>,
    ws_ref: &PreparedWorkspace,
    first_prompt: Option<String>,
) -> anyhow::Result<()> {
    let task = state.store.get_task(task_id).await.map_err(|e| anyhow::anyhow!(e.message))?.ok_or_else(|| anyhow::anyhow!("workflow task not found"))?;
    let base_cwd = ws_ref.effective_cwd.clone();
    let parent_mobile = state.store.get_task_mobile_spec(task_id).await;

    if state.store.get_workflow_spec(task_id).await.is_none() {
        let s = builtin_workflow_with_verify(first_prompt.as_deref().unwrap_or(&task.objective), parent_mobile.clone(), &task.verify_commands);
        state.store.set_task_workflow_spec(task_id, &serde_json::to_string(&s)?).await.ok();
    }

    let initial_spec = load_spec(state, task_id).await.unwrap_or_else(|| builtin_workflow_with_verify(&task.objective, parent_mobile.clone(), &task.verify_commands));
    if let Err(e) = validate_dag(&initial_spec) {
        state.store.patch_task(task_id, json!({ "status": "failed" })).await.ok();
        state.store.append_event(Some(task_id.to_string()), None, "workflow_invalid", json!({ "error": e })).await.ok();
        return Ok(());
    }

    // Initialize rows ONLY for nodes that do not yet have a runtime row: never reset done/skipped/waiting_gate.
    let existing_rows = state.store.list_workflow_nodes(task_id).await;
    for n in &initial_spec.nodes {
        if !existing_rows.iter().any(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str())) {
            state.store.upsert_workflow_node(task_id, &n.id, &n.title, &n.kind, "pending", None, "", Some(0)).await.ok();
        }
    }
    let rows_sync = state.store.list_workflow_nodes(task_id).await;
    sync_plan(&state.store, task_id, &initial_spec, &rows_sync).await;
    state.store.patch_task(task_id, json!({ "status": "running" })).await.ok();
    state.store.append_event(Some(task_id.to_string()), None, "workflow_started", json!({ "name": initial_spec.name, "nodeCount": initial_spec.nodes.len(), "graphVersion": initial_spec.graph_version, "integrationCwd": base_cwd })).await.ok();

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<NodeOutcome>();
    let mut running: HashMap<String, RunningNode> = HashMap::new();

    loop {
        if rt.flags.cancel_requested.load(Ordering::SeqCst) || rt.cancel_signal.load(Ordering::SeqCst) {
            for r in state.store.list_workflow_nodes(task_id).await.iter() {
                if r.get("status").and_then(Value::as_str) == Some("running") {
                    if let Some(cid) = r.get("childTaskId").and_then(Value::as_str) {
                        state.supervisor.cancel_task(state, cid).await.ok();
                    }
                    let nid = r.get("nodeId").and_then(Value::as_str).unwrap_or("");
                    let nt = r.get("title").and_then(Value::as_str).unwrap_or(nid);
                    let nk = r.get("kind").and_then(Value::as_str).unwrap_or("agent");
                    if !nid.is_empty() {
                        state.store.upsert_workflow_node(task_id, nid, nt, nk, "cancelled", None, "工作流已取消", None).await.ok();
                    }
                }
            }
            state.store.update_task_status(task_id, "cancelled", Some("task_cancelled")).await.ok();
            return Ok(());
        }

        let Some(spec) = load_spec(state, task_id).await else {
            state.store.patch_task(task_id, json!({ "status": "failed" })).await.ok();
            state.store.append_event(Some(task_id.to_string()), None, "task_failed", json!({ "error": "工作流 spec 丢失或解析失败" })).await.ok();
            return Ok(());
        };
        if let Err(e) = validate_dag(&spec) {
            state.store.patch_task(task_id, json!({ "status": "failed" })).await.ok();
            state.store.append_event(Some(task_id.to_string()), None, "task_failed", json!({ "error": format!("动态图拓扑校验失败: {}", e) })).await.ok();
            return Ok(());
        }
        let spec_by_id: HashMap<String, WorkflowNodeSpec> = spec.nodes.iter().map(|n| (n.id.clone(), n.clone())).collect();

        // Insert DB rows for newly added spec nodes without touching existing statuses.
        let cur_rows_pre = state.store.list_workflow_nodes(task_id).await;
        for n in &spec.nodes {
            if !cur_rows_pre.iter().any(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str())) {
                state.store.upsert_workflow_node(task_id, &n.id, &n.title, &n.kind, "pending", None, "", Some(0)).await.ok();
            }
        }

        // Drain node outcomes; ignore stale outcomes (node retried, cancelled or removed meanwhile).
        while let Ok(out) = out_rx.try_recv() {
            running.remove(&out.node_id);
            let Some(node) = spec_by_id.get(&out.node_id) else { continue };
            let cur_row = state.store.list_workflow_nodes(task_id).await.into_iter().find(|r| r.get("nodeId").and_then(Value::as_str) == Some(out.node_id.as_str()));
            let (cur_st, cur_att) = cur_row.as_ref().map(|r| (
                r.get("status").and_then(Value::as_str).unwrap_or("").to_string(),
                r.get("attempt").and_then(Value::as_i64).unwrap_or(0),
            )).unwrap_or_default();
            if cur_st != "running" || cur_att != out.attempt {
                state.store.append_event(Some(task_id.to_string()), None, "workflow_stale_outcome_ignored", json!({ "nodeId": out.node_id, "outcomeAttempt": out.attempt, "currentStatus": cur_st, "currentAttempt": cur_att })).await.ok();
                continue;
            }

            if out.cancelled {
                state.store.upsert_workflow_node(task_id, &out.node_id, &node.title, &node.kind, "cancelled", out.child_task_id.as_deref(), &out.summary, None).await.ok();
                state.store.append_event(Some(task_id.to_string()), None, "workflow_node_cancelled", json!({ "nodeId": out.node_id, "summary": out.summary })).await.ok();
            } else if out.ok {
                state.store.upsert_workflow_node(task_id, &out.node_id, &node.title, &node.kind, "done", out.child_task_id.as_deref(), &out.summary, None).await.ok();
                state.store.upsert_hypothesis(task_id, &format!("wf_{}", out.node_id), &format!("工作流节点「{}」达成目标", node.title), "supported", &out.summary).await.ok();
                state.store.append_event(Some(task_id.to_string()), None, "workflow_node_done", json!({ "nodeId": out.node_id, "kind": node.kind, "attempt": out.attempt, "summary": out.summary })).await.ok();
            } else if node.optional.unwrap_or(false) {
                state.store.upsert_workflow_node(task_id, &out.node_id, &node.title, &node.kind, "skipped", out.child_task_id.as_deref(), &format!("可选节点未通过已跳过: {}", out.summary), None).await.ok();
                state.store.upsert_hypothesis(task_id, &format!("wf_{}", out.node_id), &format!("可选工作流节点「{}」本轮未达成（已跳过）", node.title), "rejected", &out.summary).await.ok();
            } else {
                state.store.upsert_hypothesis(task_id, &format!("wf_{}", out.node_id), &format!("工作流节点「{}」本轮尝试可达成", node.title), "rejected", &out.summary).await.ok();
                state.store.append_event(Some(task_id.to_string()), None, "workflow_node_failed", json!({ "nodeId": out.node_id, "infraBusy": out.infra_busy, "attempt": out.attempt, "summary": out.summary })).await.ok();
                let title = if out.infra_busy { format!("节点「{}」因资源占用暂停", node.title) } else { format!("节点「{}」执行失败", node.title) };
                let choices = vec![
                    GateChoice { id: "retry_node".into(), label: "重试此节点".into() },
                    GateChoice { id: "skip_node".into(), label: "人工跳过并继续下游".into() },
                    GateChoice { id: "abort".into(), label: "终止整个工作流".into() },
                ];
                let created = state.store.create_gate(Some(task_id.to_string()), "workflow_node_failed", &title, &out.summary, if out.infra_busy { "medium" } else { "high" },
                    &json!({ "kind": "workflow_node_failed", "nodeId": out.node_id, "attempt": out.attempt }),
                    choices, Some("retry_node".into()), json!({ "nodeId": out.node_id, "nodeAttempt": out.attempt }),
                    Some(format!("wfnf:{}:{}:a{}", task_id, out.node_id, out.attempt))).await;
                state.store.upsert_workflow_node(task_id, &out.node_id, &node.title, &node.kind, "waiting_gate", out.child_task_id.as_deref(), &out.summary, None).await.ok();
                if let Ok((g, _)) = created {
                    state.hub.publish_push("overview", json!({ "reason": "workflow_node_failed", "gateId": g.id, "taskId": task_id }));
                }
            }
            let rows = state.store.list_workflow_nodes(task_id).await;
            sync_plan(&state.store, task_id, &spec, &rows).await;
            state.hub.publish_push("overview", json!({ "reason": "workflow_progress", "taskId": task_id }));
        }

        // Consume resolved workflow_node_failed gates durably via node state transition (no in-memory set).
        if let Ok(resolved) = state.store.list_gates(Some("resolved".into()), Some(task_id.to_string()), 100).await {
            for g in resolved.iter().filter(|g| g.kind == "workflow_node_failed") {
                let ctx = state.store.get_gate_context(&g.id).await;
                let nid = ctx.get("nodeId").and_then(Value::as_str).unwrap_or("").to_string();
                if nid.is_empty() || !spec_by_id.contains_key(&nid) { continue; }
                let rows = state.store.list_workflow_nodes(task_id).await;
                let Some(row) = rows.iter().find(|r| r.get("nodeId").and_then(Value::as_str) == Some(nid.as_str())) else { continue };
                if row.get("status").and_then(Value::as_str) != Some("waiting_gate") { continue; }
                let row_att = row.get("attempt").and_then(Value::as_i64).unwrap_or(0);
                let ctx_att = ctx.get("nodeAttempt").and_then(Value::as_i64).unwrap_or(row_att);
                if ctx_att != row_att { continue; }

                let n = &spec_by_id[&nid];
                match g.choice.as_deref().unwrap_or("") {
                    "retry_node" => {
                        state.store.upsert_workflow_node(task_id, &nid, &n.title, &n.kind, "pending", None, "人工批准重试此节点", None).await.ok();
                        state.store.append_event(Some(task_id.to_string()), None, "workflow_gate_consumed", json!({ "gateId": g.id, "nodeId": nid, "action": "retry_node" })).await.ok();
                    }
                    "skip_node" => {
                        state.store.upsert_workflow_node(task_id, &nid, &n.title, &n.kind, "skipped", None, "人工批准跳过此节点继续下游", None).await.ok();
                        state.store.append_event(Some(task_id.to_string()), None, "workflow_gate_consumed", json!({ "gateId": g.id, "nodeId": nid, "action": "skip_node" })).await.ok();
                    }
                    "abort" => {
                        rt.flags.cancel_requested.store(true, Ordering::SeqCst);
                        rt.cancel_signal.store(true, Ordering::SeqCst);
                    }
                    _ => {}
                }
            }
        }

        // Consume resolved workflow budget gates (dedup persisted in meta).
        if let Ok(resolved_b) = state.store.list_gates(Some("resolved".into()), Some(task_id.to_string()), 50).await {
            for g in resolved_b.iter().filter(|g| g.kind == "budget") {
                let done_key = format!("wf_budget_done:{}", g.id);
                if state.store.meta_get(&done_key).await.is_some() { continue; }
                let ctx = state.store.get_gate_context(&g.id).await;
                if !ctx.get("workflowBudget").and_then(Value::as_bool).unwrap_or(false) { continue; }
                match g.choice.as_deref().unwrap_or("") {
                    "continue_more" => {
                        let b = state.store.get_task(task_id).await.ok().flatten().and_then(|t| t.budget_usd).unwrap_or(0.0);
                        let next_b = (b + if b > 0.0 { b } else { 5.0 }).max(1.0);
                        state.store.patch_task(task_id, json!({ "budgetUsd": next_b })).await.ok();
                    }
                    "abort" => {
                        rt.flags.cancel_requested.store(true, Ordering::SeqCst);
                        rt.cancel_signal.store(true, Ordering::SeqCst);
                    }
                    _ => {}
                }
                state.store.meta_set(&done_key, "1").await.ok();
            }
        }

        // Aggregate child spend onto parent task cost ledger.
        let child_spent = state.store.sum_child_spent(task_id).await;
        let parent_task_now = state.store.get_task(task_id).await.ok().flatten();
        if let Some(pt) = &parent_task_now {
            if (pt.spent_usd - child_spent).abs() > 1e-9 {
                state.store.patch_task(task_id, json!({ "spentUsd": child_spent })).await.ok();
            }
        }

        let rows = state.store.list_workflow_nodes(task_id).await;
        let mut status_map: HashMap<String, (String, i64)> = HashMap::new();
        for r in &rows {
            let id = r.get("nodeId").and_then(Value::as_str).unwrap_or("").to_string();
            let st = r.get("status").and_then(Value::as_str).unwrap_or("pending").to_string();
            let att = r.get("attempt").and_then(Value::as_i64).unwrap_or(0);
            status_map.insert(id, (st, att));
        }

        let open_parent_gates = state.store.list_gates(Some("open".into()), Some(task_id.to_string()), 100).await.unwrap_or_default();
        if let Some(pt) = state.store.get_task(task_id).await.ok().flatten() {
            if !open_parent_gates.is_empty() && pt.status != "waiting_gate" && pt.status != "cancelled" {
                state.store.patch_task(task_id, json!({ "status": "waiting_gate" })).await.ok();
            } else if open_parent_gates.is_empty() && pt.status == "waiting_gate" {
                state.store.patch_task(task_id, json!({ "status": "running" })).await.ok();
            }
        }

        let max_parallel = spec.max_parallel.unwrap_or(3).clamp(1, 16);
        let budget_exceeded = parent_task_now.as_ref().and_then(|t| t.budget_usd).map(|b| child_spent >= b).unwrap_or(false);
        let has_open_budget_gate = open_parent_gates.iter().any(|g| g.kind == "budget");
        if budget_exceeded && !has_open_budget_gate {
            let b = parent_task_now.as_ref().and_then(|t| t.budget_usd).unwrap_or(0.0);
            let last_key = format!("wf_budget_last:{}", task_id);
            if state.store.meta_get(&last_key).await.as_deref() != Some(format!("{}", b).as_str()) {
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
                    state.store.meta_set(&last_key, &format!("{}", b)).await.ok();
                    state.hub.publish_push("overview", json!({ "reason": "workflow_budget_gate", "gateId": g.id, "taskId": task_id }));
                }
            }
        }

        // Drain user directives queued while no child agent was immediately steerable.
        let mut directives: Vec<String> = Vec::new();
        if let Ok(items) = state.store.drain_queued_steer(task_id, 20).await {
            for (_, txt) in items {
                if !txt.trim().is_empty() { directives.push(txt); }
            }
        }
        let directives_md = directives.join("\n\n");
        let directives_consumed = !directives_md.is_empty();

        let pctx = ParentContext {
            verify_commands: parent_task_now.as_ref().map(|t| t.verify_commands.clone()).unwrap_or_default(),
            protected_paths: parent_task_now.as_ref().map(|t| t.protected_paths.clone()).unwrap_or_default(),
            autonomy_profile: parent_task_now.as_ref().map(|t| t.autonomy_profile.clone()).unwrap_or_else(|| "A2".into()),
            driver_kind: parent_task_now.as_ref().map(|t| t.driver_kind.clone()).unwrap_or_else(|| "omp-rpc".into()),
            max_attempts: parent_task_now.as_ref().map(|t| t.max_attempts).unwrap_or(4),
            mobile: parent_mobile.clone(),
        };

        if !budget_exceeded {
            for n in &spec.nodes {
                if running.len() >= max_parallel { break; }
                if running.contains_key(&n.id) { continue; }
                let (cur_st, att) = status_map.get(&n.id).cloned().unwrap_or(("pending".into(), 0));
                if cur_st != "pending" { continue; }
                let deps_ok = n.depends_on.iter().all(|d| matches!(status_map.get(d).map(|x| x.0.as_str()), Some("done") | Some("skipped")));
                if !deps_ok { continue; }

                let target_cwd_s = resolve_node_cwd(n.cwd.as_deref(), &base_cwd).to_string_lossy().into_owned();
                if running.values().any(|r| r.target_cwd == target_cwd_s) {
                    // Conflict domain: two concurrently executing nodes must not mutate the same target directory.
                    continue;
                }

                let mut ups: Vec<String> = Vec::new();
                for d in &n.depends_on {
                    if let Some(r) = rows.iter().find(|r| r.get("nodeId").and_then(Value::as_str) == Some(d.as_str())) {
                        if let Some(sm) = r.get("summary").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                            ups.push(format!("- {}: {}", d, truncate_chars(sm, 1600)));
                        }
                    }
                }
                let upstream_md = ups.join("\n");
                let prev_summary = rows.iter().find(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()))
                    .and_then(|r| r.get("summary").and_then(Value::as_str)).unwrap_or("").to_string();

                let new_attempt = att + 1;
                state.store.upsert_workflow_node(task_id, &n.id, &n.title, &n.kind, "running", None, "", Some(new_attempt)).await.ok();
                running.insert(n.id.clone(), RunningNode { target_cwd: target_cwd_s });

                let st_c = state.clone();
                let n_clone = n.clone();
                let bcwd = base_cwd.clone();
                let pctx_c = pctx.clone();
                let dirs_c = if n.kind == "agent" && directives_consumed { directives_md.clone() } else { String::new() };
                let tx_c = out_tx.clone();
                let tid_c = task_id.to_string();
                let cancel_c = rt.cancel_signal.clone();
                tokio::spawn(async move {
                    let out = execute_node(&st_c, &tid_c, &n_clone, new_attempt, &bcwd, &upstream_md, &prev_summary, &dirs_c, &pctx_c, cancel_c).await;
                    let _ = tx_c.send(out);
                });
            }
        }

        // Completion check over current active spec and runtime rows.
        let rows_now = state.store.list_workflow_nodes(task_id).await;
        let all_nodes_terminal = !spec.nodes.is_empty() && spec.nodes.iter().all(|n| row_is_terminal(&rows_now, &n.id));
        if all_nodes_terminal && running.is_empty() {
            let done_cnt = rows_now.iter().filter(|r| r.get("status").and_then(Value::as_str) == Some("done")).count();
            state.store.upsert_work_unit(task_id, &format!("wf_{}", task_id), "工作流编排完成", "done").await.ok();
            state.store.patch_task(task_id, json!({ "status": "done", "activeRunId": Value::Null })).await.ok();
            let summary = format!("工作流「{}」（图 v{}）已完成：{} 个节点完成，{} 个跳过", spec.name.clone().unwrap_or_default(), spec.graph_version, done_cnt, rows_now.len().saturating_sub(done_cnt));
            state.store.append_event(Some(task_id.to_string()), None, "task_done", json!({ "summary": summary, "graphVersion": spec.graph_version })).await.ok();
            state.hub.publish_push("overview", json!({ "reason": "task_done", "taskId": task_id }));
            return Ok(());
        }

        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            _ = rt.wf_notify.notified() => {}
        }
    }
}

fn row_is_terminal(rows: &[Value], node_id: &str) -> bool {
    rows.iter().find(|r| r.get("nodeId").and_then(Value::as_str) == Some(node_id))
        .and_then(|r| r.get("status").and_then(Value::as_str))
        .map(|s| matches!(s, "done" | "skipped"))
        .unwrap_or(false)
}

async fn load_spec(state: &Arc<AppState>, task_id: &str) -> Option<WorkflowSpec> {
    state.store.get_workflow_spec(task_id).await.and_then(|v| serde_json::from_value::<WorkflowSpec>(v).ok())
}

async fn sync_plan(store: &crate::store::Store, parent_id: &str, spec: &WorkflowSpec, rows: &[Value]) {
    for n in &spec.nodes {
        let st = rows.iter().find(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()))
            .and_then(|r| r.get("status").and_then(Value::as_str)).unwrap_or("pending");
        let mapped = match st { "done" | "skipped" => "done", "running" | "waiting_gate" => "running", _ => "pending" };
        store.upsert_work_unit(parent_id, &format!("wfnode_{}", n.id), &format!("{} [{}]", n.title, node_kind_label(&n.kind)), mapped).await.ok();
    }
}
