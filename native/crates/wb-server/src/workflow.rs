//! Declarative multi-node DAG workflow engine.
//! Runs as a dedicated Supervisor loop branch for mode="workflow": the parent task orchestrates
//! child agent tasks (with isolated workspaces & existing self-repair loops), shell command nodes
//! and mobile verification nodes in topological order with bounded parallelism.

use crate::mobile::{self, MobileVerifySpec};
use crate::supervisor::Supervisor;
use crate::AppState;
use std::sync::atomic::Ordering;
use crate::types::{now_ms, truncate_chars, LaunchRequest};
use crate::verify;
use serde::{Deserialize, Serialize};
use schemars::JsonSchema;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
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
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowSpec {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub max_parallel: Option<usize>,
    pub nodes: Vec<WorkflowNodeSpec>,
}

pub fn builtin_workflow(goal: &str, cwd: &str, mobile: Option<MobileVerifySpec>) -> WorkflowSpec {
    let mut nodes = vec![WorkflowNodeSpec {
        id: "impl".into(),
        title: "理解与代码实现（含单元自修复）".into(),
        kind: "agent".into(),
        goal: Some(goal.to_string()),
        cwd: if cwd.is_empty() { None } else { Some(cwd.to_string()) },
        driver_kind: None, isolation_mode: None, verify_commands: Vec::new(),
        command: None, mobile: None, depends_on: Vec::new(), optional: None, timeout_sec: Some(45 * 60),
    }];
    if let Some(mut ms) = mobile {
        if ms.platform.trim().is_empty() { ms.platform = "ios".into(); }
        nodes.push(WorkflowNodeSpec {
            id: "mobile_verify".into(),
            title: "移动端构建安装与 UI 自动化验收".into(),
            kind: "mobile".into(),
            goal: None, cwd: if cwd.is_empty() { None } else { Some(cwd.to_string()) },
            driver_kind: None, isolation_mode: None, verify_commands: Vec::new(),
            command: None, mobile: Some(ms), depends_on: vec!["impl".into()], optional: None, timeout_sec: Some(30 * 60),
        });
    } else {
        nodes.push(WorkflowNodeSpec {
            id: "check".into(),
            title: "独立命令复验".into(),
            kind: "command".into(),
            goal: None, cwd: if cwd.is_empty() { None } else { Some(cwd.to_string()) },
            driver_kind: None, isolation_mode: None, verify_commands: Vec::new(),
            command: None, mobile: None, depends_on: vec!["impl".into()], optional: None, timeout_sec: Some(15 * 60),
        });
    }
    WorkflowSpec { name: Some("内置双阶段交付工作流".into()), max_parallel: Some(3), nodes }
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
    for n in &spec.nodes { indeg.insert(n.id.as_str(), n.depends_on.len()); }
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

struct NodeOutcome {
    node_id: String,
    ok: bool,
    infra_busy: bool,
    summary: String,
    child_task_id: Option<String>,
}

fn node_kind_label(kind: &str) -> &'static str {
    match kind { "agent" => "智能体实现", "command" => "命令验证", "mobile" => "移动端验收", _ => "节点" }
}

fn execute_node(state: &Arc<AppState>, parent_task_id: &str, node: &WorkflowNodeSpec, attempt: i64, base_cwd: &str, upstream_md: &str, parent_mobile: Option<MobileVerifySpec>) -> std::pin::Pin<Box<dyn std::future::Future<Output = NodeOutcome> + Send>> {
    Box::pin(execute_node_inner(state.clone(), parent_task_id.to_string(), node.clone(), attempt, base_cwd.to_string(), upstream_md.to_string(), parent_mobile))
}

async fn execute_node_inner(state: Arc<AppState>, parent_task_id: String, node: WorkflowNodeSpec, attempt: i64, base_cwd: String, upstream_md: String, parent_mobile: Option<MobileVerifySpec>) -> NodeOutcome {
    let effective_cwd = node.cwd.clone().unwrap_or_else(|| base_cwd.to_string());
    let timeout = std::time::Duration::from_secs(node.timeout_sec.unwrap_or(45 * 60).min(3 * 60 * 60));

    match node.kind.as_str() {
        "agent" => {
            let child_goal = format!(
                "{}\n\n{}{}",
                node.goal.clone().unwrap_or_else(|| parent_task_id.to_string()),
                if upstream_md.is_empty() { String::new() } else { format!("## 上游节点交付摘要（已验证结论，避免重复摸索）\n{}\n\n", truncate_chars(&upstream_md, 7000)) },
                "(注：你属于父工作流的子任务，只负责完成本节点职责并通过独立验收，无需重复其他节点的任务。)",
            );
            let full_goal = if node.goal.as_deref().unwrap_or("").trim().is_empty() {
                format!("完成工作流节点「{}」\n\n{}", node.title, if upstream_md.is_empty() { "请检查当前代码库状态并推进剩余工作。".into() } else { format!("上游交付摘要：\n{}", truncate_chars(&upstream_md, 5000)) })
            } else { child_goal };

            let req = LaunchRequest {
                goal: full_goal,
                title: Some(format!("{} · {}", node.title, parent_task_id)),
                mode: Some("autonomy".into()),
                cwd: if effective_cwd.is_empty() { None } else { Some(effective_cwd.clone()) },
                driver_kind: node.driver_kind.clone().or(Some("omp-rpc".into())),
                isolation_mode: node.isolation_mode.clone().or(Some("auto".into())),
                autonomy_profile: None, verify_commands: node.verify_commands.clone(), protected_paths: Vec::new(),
                acceptance_contract: None, budget_usd: None, max_attempts: Some(4),
                idempotency_key: Some(format!("wf:{}:{}:a{}", parent_task_id, node.id, attempt)),
                auto_start: false, parent_task_id: Some(parent_task_id.clone()), pool_slot_id: None, driver_command: None,
                mobile: None, workflow_spec: None,
            };
            let (child, _) = match state.store.create_task(&req, "autonomy").await {
                Ok(v) => v,
                Err(e) => return NodeOutcome { node_id: node.id.clone(), ok: false, infra_busy: false, summary: format!("创建子任务失败: {}", e.message), child_task_id: None },
            };
            if state.supervisor.spawn_loop(state.clone(), &child.id, None).await.is_err() {
                return NodeOutcome { node_id: node.id.clone(), ok: false, infra_busy: false, summary: "启动子任务闭环失败".into(), child_task_id: Some(child.id) };
            }
            let child_id = child.id.clone();
            state.store.upsert_workflow_node(&parent_task_id, &node.id, &node.title, &node.kind, "running", Some(&child_id), "", None).await.ok();
            let started = now_ms();
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                let t = match state.store.get_task(&child_id).await { Ok(Some(t)) => t, _ => continue };
                if matches!(t.status.as_str(), "done" | "failed" | "stagnated" | "cancelled") {
                    let runs = state.store.recent_runs(&child_id, 3).await.unwrap_or_default();
                    let ver = runs.first().map(|r| r.summary.clone()).unwrap_or_default();
                    let last_msg = state.store.last_agent_message(&child_id).await.unwrap_or_else(|| t.title.clone());
                    let ok = t.status == "done";
                    let summary = format!("子任务 {} 状态 {}（尝试 {} 轮，独立验收：{}）。产出说明：{}", child_id, t.status, t.attempt, truncate_chars(&ver, 400), truncate_chars(&last_msg, 1000));
                    return NodeOutcome { node_id: node.id.clone(), ok, infra_busy: false, summary: truncate_chars(&summary, 1400), child_task_id: Some(child_id) };
                }
                if now_ms() - started > timeout.as_millis() as i64 {
                    state.supervisor.cancel_task(&state, &child_id).await.ok();
                    return NodeOutcome { node_id: node.id.clone(), ok: false, infra_busy: false, summary: format!("子任务执行超时（{}秒），已自动取消", timeout.as_secs()), child_task_id: Some(child_id) };
                }
            }
        }
        "command" => {
            let cmds: Vec<String> = if let Some(c) = node.command.as_deref().filter(|s| !s.trim().is_empty()) {
                vec![c.to_string()]
            } else if !node.verify_commands.is_empty() {
                node.verify_commands.clone()
            } else {
                crate::verify::detect_verify_commands(Path::new(&effective_cwd))
            };
            if cmds.is_empty() {
                return NodeOutcome { node_id: node.id.clone(), ok: true, infra_busy: false, summary: "未配置命令，命令节点视为通过".into(), child_task_id: None };
            }
            let cwd = PathBuf::from(if effective_cwd.is_empty() { "." } else { &effective_cwd });
            let snap = verify::snapshot_protected(&cwd, &[]);
            let res = verify::execute_verification(&cmds, &cwd, &snap, timeout.as_millis() as u64).await;
            NodeOutcome { node_id: node.id.clone(), ok: res.status == "passed", infra_busy: false, summary: truncate_chars(&format!("{}：{}", res.summary, res.log_digest.get("summary").and_then(Value::as_str).unwrap_or("")), 1200), child_task_id: None }
        }
        "mobile" => {
            let mut ms = node.mobile.clone().or(parent_mobile).unwrap_or_default();
            if ms.platform.trim().is_empty() { ms.platform = "ios".into(); }
            let cwd = PathBuf::from(if effective_cwd.is_empty() { "." } else { &effective_cwd });
            let res = mobile::run_mobile_verify(&state.store, &parent_task_id, &cwd, &ms).await;
            NodeOutcome { node_id: node.id.clone(), ok: res.passed, infra_busy: res.status == "infra_busy", summary: truncate_chars(&res.summary, 1400), child_task_id: None }
        }
        _ => NodeOutcome { node_id: node.id.clone(), ok: false, infra_busy: false, summary: format!("未知节点类型 {}", node.kind), child_task_id: None },
    }
}

pub async fn run_workflow_loop(sup: &Supervisor, state: &Arc<AppState>, task_id: &str, rt: &Arc<crate::supervisor::TaskRuntime>, first_prompt: Option<String>) -> anyhow::Result<()> {
    let task = state.store.get_task(task_id).await.map_err(|e| anyhow::anyhow!(e.message))?.ok_or_else(|| anyhow::anyhow!("workflow task not found"))?;
    let base_cwd = task.effective_cwd.clone();
    let parent_mobile = state.store.get_task_mobile_spec(task_id).await;

    let spec: WorkflowSpec = match state.store.get_workflow_spec(task_id).await {
        Some(v) => serde_json::from_value(v)?,
        None => {
            let s = builtin_workflow(first_prompt.as_deref().unwrap_or(&task.objective), &base_cwd, parent_mobile.clone());
            state.store.set_task_workflow_spec(task_id, &serde_json::to_string(&s)?).await.ok();
            s
        }
    };

    if let Err(e) = validate_dag(&spec) {
        state.store.patch_task(task_id, json!({ "status": "failed" })).await.ok();
        state.store.append_event(Some(task_id.to_string()), None, "workflow_invalid", json!({ "error": e })).await.ok();
        return Ok(());
    }

    let max_parallel = spec.max_parallel.unwrap_or(3).clamp(1, 8);
    let spec_by_id: HashMap<String, WorkflowNodeSpec> = spec.nodes.iter().map(|n| (n.id.clone(), n.clone())).collect();

    // Initialize node rows & project node titles into parent work_units (for unified UI plan views)
    for n in &spec.nodes {
        state.store.upsert_workflow_node(task_id, &n.id, &n.title, &n.kind, "pending", None, "", None).await.ok();
    }
    let rows_sync = state.store.list_workflow_nodes(task_id).await; sync_plan(&state.store, task_id, &spec, &rows_sync).await;
    state.store.patch_task(task_id, json!({ "status": "running" })).await.ok();
    state.store.append_event(Some(task_id.to_string()), None, "workflow_started", json!({ "name": spec.name, "nodeCount": spec.nodes.len() })).await.ok();

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<NodeOutcome>();
    let mut running: HashMap<String, i64> = HashMap::new(); // node_id -> attempt
    let mut handled_gates: HashSet<String> = HashSet::new();

    loop {
        if rt.flags.cancel_requested.load(Ordering::SeqCst) {
            let rows = state.store.list_workflow_nodes(task_id).await;
            for r in &rows {
                if let Some(cid) = r.get("childTaskId").and_then(Value::as_str) {
                    if matches!(r.get("status").and_then(Value::as_str), Some("running")) {
                        sup.cancel_task(state, cid).await.ok();
                    }
                }
            }
            state.store.update_task_status(task_id, "cancelled", Some("task_cancelled")).await.ok();
            return Ok(());
        }

        // Drain node outcomes
        while let Ok(out) = out_rx.try_recv() {
            running.remove(&out.node_id);
            let node = match spec_by_id.get(&out.node_id) { Some(n) => n.clone(), None => continue };
            if out.ok {
                state.store.upsert_workflow_node(task_id, &out.node_id, &node.title, &node.kind, "done", out.child_task_id.as_deref(), &out.summary, None).await.ok();
                state.store.upsert_hypothesis(task_id, &format!("wf_{}", out.node_id), &format!("工作流节点「{}」达成目标", node.title), "supported", &out.summary).await.ok();
                state.store.append_event(Some(task_id.to_string()), None, "workflow_node_done", json!({ "nodeId": out.node_id, "kind": node.kind, "summary": out.summary })).await.ok();
            } else {
                state.store.upsert_hypothesis(task_id, &format!("wf_{}", out.node_id), &format!("工作流节点「{}」本轮尝试可达成", node.title), "rejected", &out.summary).await.ok();
                state.store.append_event(Some(task_id.to_string()), None, "workflow_node_failed", json!({ "nodeId": out.node_id, "infraBusy": out.infra_busy, "summary": out.summary })).await.ok();
                if node.optional.unwrap_or(false) {
                    state.store.upsert_workflow_node(task_id, &out.node_id, &node.title, &node.kind, "skipped", out.child_task_id.as_deref(), &format!("可选节点失败已跳过: {}", out.summary), None).await.ok();
                } else {
                    let title = if out.infra_busy { format!("节点「{}」因资源占用暂停", node.title) } else { format!("节点「{}」执行失败", node.title) };
                    let choices = vec![
                        crate::types::GateChoice { id: "retry_node".into(), label: "重试此节点".into() },
                        crate::types::GateChoice { id: "skip_node".into(), label: "人工跳过并继续下游".into() },
                        crate::types::GateChoice { id: "abort".into(), label: "终止整个工作流".into() },
                    ];
                    let created = state.store.create_gate(Some(task_id.to_string()), "workflow_node_failed", &title, &out.summary, if out.infra_busy { "medium" } else { "high" },
                        &json!({ "kind": "workflow_node_failed", "nodeId": out.node_id }), choices, Some("retry_node".into()), json!({ "nodeId": out.node_id }), None).await;
                    state.store.upsert_workflow_node(task_id, &out.node_id, &node.title, &node.kind, "waiting_gate", out.child_task_id.as_deref(), &out.summary, None).await.ok();
                    if let Ok((g, _)) = created {
                        state.hub.publish_push("overview", json!({ "reason": "workflow_node_failed", "gateId": g.id, "taskId": task_id }));
                    }
                }
            }
            let rows = state.store.list_workflow_nodes(task_id).await;
            sync_plan(&state.store, task_id, &spec, &rows).await;
            state.hub.publish_push("overview", json!({ "reason": "workflow_progress", "taskId": task_id }));
        }

        // Handle resolved workflow_node_failed gates
        if let Ok(resolved) = state.store.list_gates(Some("resolved".into()), Some(task_id.to_string()), 50).await {
            for g in resolved {
                if g.kind != "workflow_node_failed" || handled_gates.contains(&g.id) { continue; }
                let ctx = state.store.get_gate_context(&g.id).await;
                let nid = ctx.get("nodeId").and_then(Value::as_str).unwrap_or("").to_string();
                if nid.is_empty() { handled_gates.insert(g.id.clone()); continue; }
                let choice = g.choice.as_deref().unwrap_or("");
                handled_gates.insert(g.id.clone());
                if let Some(n) = spec_by_id.get(&nid) {
                    match choice {
                        "retry_node" | "allow_once" => {
                            state.store.upsert_workflow_node(task_id, &nid, &n.title, &n.kind, "pending", None, "人工批准重试此节点", None).await.ok();
                        }
                        "skip_node" => {
                            state.store.upsert_workflow_node(task_id, &nid, &n.title, &n.kind, "skipped", None, "人工批准跳过此节点继续下游", None).await.ok();
                        }
                        "abort" => {
                            rt.flags.cancel_requested.store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                        _ => {}
                    }
                }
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

        // Schedule ready nodes within parallelism budget
        for n in &spec.nodes {
            if running.len() >= max_parallel { break; }
            if running.contains_key(&n.id) { continue; }
            let (cur_st, att) = status_map.get(&n.id).cloned().unwrap_or(("pending".into(), 0));
            if cur_st != "pending" { continue; }
            let deps_ok = n.depends_on.iter().all(|d| matches!(status_map.get(d).map(|x| x.0.as_str()), Some("done") | Some("skipped")));
            if !deps_ok { continue; }

            // Build upstream summary from completed dependencies (or all done nodes if no direct deps listed)
            let mut ups: Vec<String> = Vec::new();
            for d in &n.depends_on {
                if let Some(r) = rows.iter().find(|r| r.get("nodeId").and_then(Value::as_str) == Some(d.as_str())) {
                    if let Some(sm) = r.get("summary").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        ups.push(format!("- {}: {}", d, truncate_chars(sm, 1600)));
                    }
                }
            }
            let upstream_md = ups.join("\n");

            let new_attempt = att + 1;
            state.store.upsert_workflow_node(task_id, &n.id, &n.title, &n.kind, "running", None, "", Some(new_attempt)).await.ok();
            running.insert(n.id.clone(), new_attempt);

            let st_c = state.clone();
            let n_clone = n.clone();
            let bcwd = base_cwd.clone();
            let pmp = parent_mobile.clone();
            let tx_c = out_tx.clone();
            let tid_c = task_id.to_string();
            let _ = sup;
            tokio::spawn(async move {
                let out = execute_node(&st_c, &tid_c, &n_clone, new_attempt, &bcwd, &upstream_md, pmp).await;
                let _ = tx_c.send(out);
            });
        }

        // Check completion
        let rows_now = state.store.list_workflow_nodes(task_id).await;
        let all_terminal = !rows_now.is_empty() && rows_now.iter().all(|r| matches!(r.get("status").and_then(Value::as_str), Some("done") | Some("skipped")));
        if all_terminal && running.is_empty() {
            let done_cnt = rows_now.iter().filter(|r| r.get("status").and_then(Value::as_str) == Some("done")).count();
            state.store.upsert_work_unit(task_id, &format!("wf_{}", task_id), "工作流编排完成", "done").await.ok();
            state.store.patch_task(task_id, json!({ "status": "done", "activeRunId": Value::Null })).await.ok();
            let summary = format!("工作流「{}」已完成：{} 个节点完成（含跳过 {} 个）", spec.name.clone().unwrap_or_default(), done_cnt, rows_now.len() - done_cnt);
            state.store.append_event(Some(task_id.to_string()), None, "task_done", json!({ "summary": summary })).await.ok();
            state.hub.publish_push("overview", json!({ "reason": "task_done", "taskId": task_id }));
            return Ok(());
        }

        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

async fn sync_plan(store: &crate::store::Store, parent_id: &str, spec: &WorkflowSpec, rows: &[Value]) {
    for n in &spec.nodes {
        let st = rows.iter().find(|r| r.get("nodeId").and_then(Value::as_str) == Some(n.id.as_str()))
            .and_then(|r| r.get("status").and_then(Value::as_str)).unwrap_or("pending");
        let mapped = match st { "done" => "done", "running" => "running", "waiting_gate" => "running", _ => "pending" };
        store.upsert_work_unit(parent_id, &format!("wfnode_{}", n.id), &format!("{} [{}]", n.title, node_kind_label(&n.kind)), mapped).await.ok();
    }
}
