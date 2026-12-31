use crate::AppState;
use crate::types::*;
use serde_json::{Value, json};
use std::sync::Mutex;
use std::time::Instant;

type DeviceCache = Mutex<Option<(Instant, Vec<DeviceLease>)>>;

static DEV_CACHE: std::sync::OnceLock<DeviceCache> = std::sync::OnceLock::new();

pub fn phase_text_cn(status: &str) -> &'static str {
    match status {
        "ready" => "就绪",
        "running" => "实现中",
        "repairing" => "自修复中",
        "verifying" => "独立验收中",
        "waiting_gate" => "待审批",
        "queued_lease" => "排队等锁",
        "stagnated" => "停滞待介入",
        "budget_exhausted" => "预算待追加",
        "done" => "已完成",
        "failed" => "失败",
        "cancelled" => "已取消",
        "paused" => "已暂停",
        "interrupted" => "已中断",
        _ => "未知",
    }
}

pub async fn build_overview(state: &AppState, limit: i64) -> Value {
    build_overview_with_filter(state, limit, crate::store::ArchiveFilter::ActiveOnly).await
}

pub async fn build_overview_with_filter(
    state: &AppState,
    limit: i64,
    archive_filter: crate::store::ArchiveFilter,
) -> Value {
    let (tasks, open_gates) = match state
        .store
        .get_overview_snapshot_with_filter(limit, archive_filter)
        .await
    {
        Ok(snap) => (snap.tasks, snap.open_gates),
        Err(_) => (Vec::new(), Vec::new()),
    };

    let mut attention = Vec::new();
    for g in &open_gates {
        let sev = match g.risk_class.as_str() {
            "critical" => "critical",
            "high" => "high",
            _ => "medium",
        };
        let kind = if g.kind == "permission" {
            "gate"
        } else {
            g.kind.as_str()
        };
        attention.push(json!({
            "id": format!("att_{}", g.id), "kind": kind, "severity": sev,
            "title": g.title, "summary": g.summary, "gateId": g.id,
            "taskId": g.task_id, "actionDigest": g.action_digest, "revision": g.revision,
            "choices": g.choices, "riskClass": g.risk_class, "createdAt": g.created_at
        }));
    }

    let open_gate_task_ids: Vec<&str> = open_gates
        .iter()
        .filter_map(|g| g.task_id.as_deref())
        .collect();
    for t in &tasks {
        if t.archived_at.is_none()
            && matches!(t.status.as_str(), "stagnated" | "budget_exhausted")
            && !open_gate_task_ids.contains(&t.id.as_str())
        {
            attention.push(json!({
                "id": format!("att_task_{}", t.id), "kind": if t.status == "stagnated" { "stagnation" } else { "budget" },
                "severity": "high", "title": if t.status == "stagnated" { format!("任务陷入停滞：{}", t.title) } else { format!("任务预算耗尽：{}", t.title) },
                "summary": format!("当前状态 {}，自动尝试 {} 轮。可打开驾驶舱查看假设账本并下发新指令。", phase_text_cn(&t.status), t.attempt),
                "taskId": t.id
            }));
        }
    }

    let mut running = 0i64;
    let mut done = 0i64;
    let mut failed = 0i64;
    let missions: Vec<Value> = tasks.iter().map(|t| {
        if t.archived_at.is_none() {
            match t.status.as_str() {
                "running" | "repairing" | "verifying" | "queued_lease" => running += 1,
                "done" => done += 1,
                "failed" | "cancelled" => failed += 1,
                _ => {}
            }
        }
        json!({
            "id": t.id, "taskId": t.id, "title": t.title, "objective": truncate_chars(&t.objective, 400),
            "status": t.status, "mode": t.mode, "driverKind": t.driver_kind,
            "autonomyProfile": t.autonomy_profile, "spentUsd": t.spent_usd, "attempt": t.attempt,
            "maxAttempts": t.max_attempts, "updatedAt": t.updated_at, "createdAt": t.created_at,
            "archivedAt": t.archived_at,
            "cwd": t.cwd, "effectiveCwd": t.effective_cwd, "poolSlotId": t.pool_slot_id,
            "threadId": t.thread_id, "phaseText": phase_text_cn(&t.status)
        })
    }).collect();

    json!({
        "attention": { "total": attention.len(), "items": attention },
        "missions": missions,
        "openGates": open_gates,
        "stats": {
            "activeTasks": running,
            "openGates": open_gates.len(),
            "doneTasks": done,
            "failedTasks": failed,
            "attentionCount": open_gates.len(),
        },
        "ts": now_ms(),
    })
}

pub async fn build_mission(state: &AppState, task_id: &str) -> RpcResult<Value> {
    let snap = state
        .store
        .get_mission_snapshot(task_id)
        .await?
        .ok_or_else(|| RpcError::not_found("task not found"))?;
    let task = snap.task;
    let hyps = snap.hypotheses;
    let decs = snap.decisions;
    let wus = snap.work_units;
    let vers = snap.verifications;
    let mut runs = snap.runs;
    let open_gates_arr: Vec<Value> = snap
        .open_gates
        .iter()
        .map(|g| serde_json::to_value(g).unwrap_or(Value::Null))
        .collect();

    let vers_json: Vec<Value> = vers.iter().map(|v| {
        json!({
            "id": v.id, "runId": v.run_id, "attempt": v.attempt, "status": v.status,
            "commands": v.commands, "treeHash": v.tree_hash, "baselineTreeHash": v.baseline_tree_hash,
            "protectedViolations": v.protected_violations, "logDigest": v.log_digest,
            "logArtifactId": v.log_artifact_id, "createdAt": v.created_at,
            "verification": {
                "status": v.status, "treeHash": v.tree_hash,
                "summary": v.log_digest.get("summary").and_then(Value::as_str).unwrap_or(""),
                "protectedViolations": v.protected_violations,
            }
        })
    }).collect();

    if let Some(first) = runs.first_mut()
        && let Some(v0) = vers.first()
    {
        first.verification = Some(json!({ "status": v0.status, "treeHash": v0.tree_hash }));
    }

    let runs_json: Vec<Value> = runs
        .iter()
        .map(|r| serde_json::to_value(r).unwrap_or(Value::Null))
        .collect();
    let plan: Vec<Value> = wus
        .iter()
        .rev()
        .map(|w| json!({ "id": w.id, "title": w.title, "status": w.status }))
        .collect();
    let in_flight = state.supervisor.is_turn_in_flight(task_id).await;
    let queued_count = snap.queued_steer_count;
    let checkpoints = snap.checkpoints;
    let is_git_repo = crate::gitops::is_git_repo(std::path::Path::new(&task.effective_cwd)).await;

    Ok(json!({
        "task": task,
        "mode": task.mode,
        "phaseText": phase_text_cn(&task.status),
        "isGitRepo": is_git_repo,
        "checkpoints": checkpoints,
        "openGates": open_gates_arr,
        "childOpenGates": snap.child_open_gates,
        "hypotheses": hyps,
        "decisions": decs,
        "workUnits": wus,
        "verifications": vers_json,
        "plan": plan,
        "runs": runs_json,
        "recentRuns": runs_json,
        "activeRunId": task.active_run_id,
        "budget": { "budgetUsd": task.budget_usd, "spentUsd": task.spent_usd, "attempt": task.attempt, "maxAttempts": task.max_attempts },
        "bindings": task.thread_id.as_ref().map(|th| json!([{ "threadId": th, "driverKind": task.driver_kind }])).unwrap_or_else(|| json!([])),
        "steerQueue": { "queuedCount": queued_count, "turnInFlight": in_flight },
        "workflowNodes": snap.workflow_nodes,
        "mobileRuns": snap.mobile_runs,
        "ts": now_ms(),
    }))
}

pub async fn build_workflow_graph(state: &AppState, task_id: &str) -> RpcResult<Value> {
    let snap = state
        .store
        .get_workflow_graph_snapshot(task_id)
        .await?
        .ok_or_else(|| RpcError::not_found("task not found"))?;
    let task = snap.task;
    let gv = snap.graph_version;
    if task.mode != "workflow" {
        let resp = workstation_protocol::GetGraphResp {
            task_id: task_id.to_string(),
            mode: task.mode,
            supported: false,
            graph_version: gv,
            max_parallel: 0,
            name: String::new(),
            verify_commands: vec![],
            cwd: String::new(),
            has_parent_mobile: false,
            spec: None,
            layout: json!({}),
            source_template_id: None,
            source_template_version: None,
            layers: vec![],
            nodes: vec![],
        };
        return serde_json::to_value(resp)
            .map_err(|e| RpcError::internal(format!("getGraph 序列化失败: {}", e)));
    }
    let spec_val = snap.workflow_spec.unwrap_or_else(|| {
        serde_json::to_value(crate::workflow::builtin_workflow_with_verify(
            &task.objective,
            None,
            &task.verify_commands,
        ))
        .unwrap_or(Value::Null)
    });
    let mut spec: crate::workflow::WorkflowSpec = serde_json::from_value(spec_val)
        .map_err(|e| RpcError::internal(format!("workflowSpec parse failed: {}", e)))?;
    spec.graph_version = gv;
    let dto_nodes = crate::workflow::merge_workflow_nodes_dtos(
        &spec,
        &snap.runtime_nodes,
        &snap.child_runtime_map,
    );
    let has_layout_nodes = snap
        .raw_layout
        .get("nodes")
        .and_then(Value::as_object)
        .map(|m| !m.is_empty())
        .unwrap_or(false);
    let layout = if has_layout_nodes {
        crate::workflow_templates::complete_layout(Some(&snap.raw_layout), &spec)
    } else {
        crate::workflow_templates::complete_layout(None, &spec)
    };
    let layers = crate::workflow::topo_layers(&spec);
    let max_parallel = spec.max_parallel.unwrap_or(3);
    let name = spec.name.clone().unwrap_or_default();
    let resp = workstation_protocol::GetGraphResp {
        task_id: task_id.to_string(),
        mode: task.mode,
        supported: true,
        graph_version: gv,
        max_parallel,
        name,
        verify_commands: task.verify_commands,
        cwd: task.effective_cwd,
        has_parent_mobile: snap.has_parent_mobile,
        spec: Some(spec),
        layout,
        source_template_id: snap.source_template_id,
        source_template_version: snap.source_template_version,
        layers,
        nodes: dto_nodes,
    };
    serde_json::to_value(resp)
        .map_err(|e| RpcError::internal(format!("getGraph 序列化失败: {}", e)))
}

pub async fn build_resources(state: &AppState) -> Value {
    let pool = state.store.list_pool_slots().await;
    let devices = {
        let lock = DEV_CACHE.get_or_init(|| Mutex::new(None));
        let cached = lock.lock().ok().and_then(|g| {
            g.as_ref().and_then(|(at, d)| {
                if at.elapsed().as_secs() < 15 {
                    Some(d.clone())
                } else {
                    None
                }
            })
        });
        match cached {
            Some(d) => d,
            None => {
                let tools = crate::mobile::MobileToolBins::from(&state.config);
                let d = crate::workspace::discover_devices_with_tools(
                    &state.store,
                    &tools,
                    crate::workspace::DEVICE_PROBE_TIMEOUT_MS,
                )
                .await;
                if let Ok(mut g) = lock.lock() {
                    *g = Some((Instant::now(), d.clone()));
                }
                d
            }
        }
    };
    let leased_slots = pool.iter().filter(|s| s.state == "leased").count();
    json!({ "poolSlots": pool, "devices": devices, "summary": { "poolTotal": pool.len(), "poolLeased": leased_slots, "devicesTotal": devices.len() } })
}
