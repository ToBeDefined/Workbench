use crate::AppState;
use crate::store::{MissionSnapshot, OverviewSnapshot};
use crate::types::*;
use serde_json::{Value, json};
use std::future::Future;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const DEFAULT_DEVICE_CACHE_TTL: Duration = Duration::from_secs(15);

pub struct DeviceCache {
    ttl: Duration,
    entry: Mutex<Option<(Instant, Vec<DeviceLease>)>>,
}

impl Default for DeviceCache {
    fn default() -> Self {
        Self::new(DEFAULT_DEVICE_CACHE_TTL)
    }
}

impl DeviceCache {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entry: Mutex::new(None),
        }
    }

    pub(crate) async fn get_or_refresh<F, Fut>(&self, probe: F) -> Vec<DeviceLease>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Vec<DeviceLease>>,
    {
        self.get_or_refresh_with(Instant::now, probe).await
    }

    pub(crate) async fn get_or_refresh_with<C, F, Fut>(
        &self,
        clock: C,
        probe: F,
    ) -> Vec<DeviceLease>
    where
        C: Fn() -> Instant,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Vec<DeviceLease>>,
    {
        let now = clock();
        let cached = self.entry.lock().ok().and_then(|g| {
            g.as_ref().and_then(|(at, d)| {
                if now.saturating_duration_since(*at) < self.ttl {
                    Some(d.clone())
                } else {
                    None
                }
            })
        });
        match cached {
            Some(d) => d,
            None => {
                let d = probe().await;
                let stamped_at = clock();
                if let Ok(mut g) = self.entry.lock() {
                    *g = Some((stamped_at, d.clone()));
                }
                d
            }
        }
    }
}

pub(crate) fn phase_text_cn(status: &str) -> &'static str {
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

pub fn phase_text_for_task(status: &str, plan_phase: Option<&str>) -> &'static str {
    match plan_phase {
        Some("awaiting_plan_approval") if status == "waiting_gate" => "等待计划审批",
        Some("planning") if matches!(status, "ready" | "running" | "repairing") => "只读规划中",
        _ => phase_text_cn(status),
    }
}

pub async fn build_overview(state: &AppState, limit: i64, include_gates: bool) -> Value {
    build_overview_with_filter(
        state,
        limit,
        crate::store::ArchiveFilter::ActiveOnly,
        include_gates,
    )
    .await
}

pub(crate) async fn build_overview_with_filter(
    state: &AppState,
    limit: i64,
    archive_filter: crate::store::ArchiveFilter,
    include_gates: bool,
) -> Value {
    let snap = state
        .store
        .get_overview_snapshot_with_filter(limit, archive_filter)
        .await
        .unwrap_or_else(|_| OverviewSnapshot {
            tasks: Vec::new(),
            open_gates: Vec::new(),
            cost_known_tasks: std::collections::HashSet::new(),
        });
    build_overview_from_snapshot(&snap, include_gates, now_ms())
}

pub(crate) fn build_overview_from_snapshot(
    snap: &OverviewSnapshot,
    include_gates: bool,
    ts: i64,
) -> Value {
    let tasks = &snap.tasks;
    let open_gates: &[GateRecord] = if include_gates { &snap.open_gates } else { &[] };

    let mut attention = Vec::new();
    for g in open_gates {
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
    for t in tasks {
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
            "model": t.model, "reasoningEffort": t.reasoning_effort,
            "autonomyProfile": t.autonomy_profile, "spentUsd": t.spent_usd,
            "costKnown": t.spent_usd > 0.0 || snap.cost_known_tasks.contains(&t.id),
            "attempt": t.attempt,
            "maxAttempts": t.max_attempts, "updatedAt": t.updated_at, "createdAt": t.created_at,
            "archivedAt": t.archived_at,
            "prProvider": t.pr_provider,
            "prUrl": t.pr_url,
            "prNumber": t.pr_number,
            "prHeadSha": t.pr_head_sha,
            "ciStatus": t.ci_status,
            "cwd": t.cwd, "effectiveCwd": t.effective_cwd, "poolSlotId": t.pool_slot_id,
            "threadId": t.thread_id, "planMode": t.plan_mode, "planPhase": t.plan_phase,
            "phaseText": phase_text_for_task(&t.status, t.plan_phase.as_deref())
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
        "ts": ts,
    })
}

pub async fn build_mission(
    state: &AppState,
    task_id: &str,
    include_gates: bool,
) -> RpcResult<Value> {
    let snap = state
        .store
        .get_mission_snapshot(task_id)
        .await?
        .ok_or_else(|| RpcError::not_found("task not found"))?;
    let in_flight = state.supervisor.is_turn_in_flight(task_id).await;
    let is_git_repo =
        crate::gitops::is_git_repo(std::path::Path::new(&snap.task.effective_cwd)).await;
    Ok(build_mission_from_snapshot(
        snap,
        in_flight,
        is_git_repo,
        include_gates,
        now_ms(),
    ))
}

pub(crate) fn build_mission_from_snapshot(
    snap: MissionSnapshot,
    in_flight: bool,
    is_git_repo: bool,
    include_gates: bool,
    ts: i64,
) -> Value {
    let task = snap.task;
    let hyps = snap.hypotheses;
    let decs = snap.decisions;
    let wus = snap.work_units;
    let vers = snap.verifications;
    let mut runs = snap.runs;
    let open_gates_arr: Vec<Value> = if include_gates {
        snap.open_gates
            .iter()
            .map(|g| serde_json::to_value(g).unwrap_or(Value::Null))
            .collect()
    } else {
        Vec::new()
    };
    let child_open_gates = if include_gates {
        snap.child_open_gates
    } else {
        Vec::new()
    };

    let vers_json: Vec<Value> = vers.iter().map(|v| {
        json!({
            "id": v.id, "taskId": v.task_id, "runId": v.run_id, "attempt": v.attempt, "status": v.status,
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
    let queued_count = snap.queued_steer_count;
    let checkpoints = snap.checkpoints;

    let run_tokens_sum: i64 = runs.iter().map(|r| r.tokens.max(0)).sum();
    let total_tokens = snap.total_tokens.max(run_tokens_sum);
    let cost_known = snap.cost_known || task.spent_usd > 0.0;

    json!({
        "task": task,
        "mode": task.mode,
        "phaseText": phase_text_for_task(&task.status, task.plan_phase.as_deref()),
        "isGitRepo": is_git_repo,
        "checkpoints": checkpoints,
        "openGates": open_gates_arr,
        "childOpenGates": child_open_gates,
        "hypotheses": hyps,
        "decisions": decs,
        "workUnits": wus,
        "verifications": vers_json,
        "plan": plan,
        "runs": runs_json,
        "recentRuns": runs_json,
        "activeRunId": task.active_run_id,
        "budget": {
            "budgetUsd": task.budget_usd,
            "spentUsd": task.spent_usd,
            "attempt": task.attempt,
            "maxAttempts": task.max_attempts,
            "totalTokens": total_tokens,
            "costKnown": cost_known,
            "contextUsed": snap.context_used,
            "contextSize": snap.context_size,
        },
        "bindings": task.thread_id.as_ref().map(|th| json!([{ "threadId": th, "driverKind": task.driver_kind }])).unwrap_or_else(|| json!([])),
        "steerQueue": { "queuedCount": queued_count, "turnInFlight": in_flight },
        "workflowNodes": snap.workflow_nodes,
        "mobileRuns": snap.mobile_runs,
        "ts": ts,
    })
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

pub(crate) async fn build_worktree_inventory(state: &AppState) -> Vec<WorktreeEntry> {
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};

    let tasks = state
        .store
        .list_tasks_with_archive(
            None,
            crate::store::ArchiveFilter::IncludeAll,
            200,
            None,
            None,
        )
        .await
        .unwrap_or_default();

    let worktrees_root = PathBuf::from(&state.config.home).join("worktrees");
    let mut entries: Vec<WorktreeEntry> = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    let mut tasks_by_id: HashMap<String, TaskRecord> = HashMap::new();

    for task in &tasks {
        tasks_by_id.insert(task.id.clone(), task.clone());
        let expected_legacy = worktrees_root.join(&task.id);
        let wt_path = if let Some(p) = task.worktree_path.as_deref().filter(|s| !s.is_empty()) {
            Some(PathBuf::from(p))
        } else if Path::new(&task.effective_cwd) == expected_legacy
            || (task.workspace_mode == "worktree"
                && tokio::fs::try_exists(&expected_legacy)
                    .await
                    .unwrap_or(false))
        {
            Some(expected_legacy)
        } else {
            None
        };

        let Some(wt_path) = wt_path else {
            continue;
        };
        let canon_key = tokio::fs::canonicalize(&wt_path)
            .await
            .unwrap_or_else(|_| wt_path.clone());
        if !seen_paths.insert(canon_key) {
            continue;
        }
        let repo_root =
            if let Some(rr) = task.worktree_repo_root.as_deref().filter(|s| !s.is_empty()) {
                Some(PathBuf::from(rr))
            } else {
                crate::gitops::resolve_worktree_repo_root(&wt_path)
                    .await
                    .or_else(|| {
                        if !task.cwd.is_empty() {
                            Some(PathBuf::from(&task.cwd))
                        } else {
                            None
                        }
                    })
            };
        let insp = crate::gitops::inspect_worktree(repo_root.as_deref(), &wt_path).await;
        entries.push(WorktreeEntry {
            path: wt_path.to_string_lossy().into_owned(),
            repo_root: repo_root.map(|p| p.to_string_lossy().into_owned()),
            task_id: Some(task.id.clone()),
            task_title: Some(task.title.clone()),
            task_status: Some(task.status.clone()),
            orphan: false,
            exists: insp.exists,
            dirty_count: insp.dirty_count,
            untracked_count: insp.untracked_count,
            ahead_of_repo_head: insp.ahead_of_repo_head,
            clean: insp.clean,
            branch: insp.branch,
            detached: insp.detached,
        });
    }

    if let Ok(mut rd) = tokio::fs::read_dir(&worktrees_root).await {
        while let Ok(Some(ent)) = rd.next_entry().await {
            let p = ent.path();
            if !tokio::fs::metadata(&p)
                .await
                .map(|m| m.is_dir())
                .unwrap_or(false)
            {
                continue;
            }
            let canon_key = tokio::fs::canonicalize(&p)
                .await
                .unwrap_or_else(|_| p.clone());
            if !seen_paths.insert(canon_key) {
                continue;
            }
            let dir_name = ent.file_name().to_string_lossy().into_owned();
            let linked_task = tasks_by_id.get(&dir_name);
            let repo_root = linked_task
                .and_then(|t| t.worktree_repo_root.as_deref())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .or(crate::gitops::resolve_worktree_repo_root(&p).await);
            let insp = crate::gitops::inspect_worktree(repo_root.as_deref(), &p).await;
            entries.push(WorktreeEntry {
                path: p.to_string_lossy().into_owned(),
                repo_root: repo_root.map(|r| r.to_string_lossy().into_owned()),
                task_id: linked_task.map(|t| t.id.clone()),
                task_title: linked_task.map(|t| t.title.clone()),
                task_status: linked_task.map(|t| t.status.clone()),
                orphan: linked_task.is_none(),
                exists: insp.exists,
                dirty_count: insp.dirty_count,
                untracked_count: insp.untracked_count,
                ahead_of_repo_head: insp.ahead_of_repo_head,
                clean: insp.clean,
                branch: insp.branch,
                detached: insp.detached,
            });
        }
    }

    entries.sort_by(|a, b| a.orphan.cmp(&b.orphan).then_with(|| a.path.cmp(&b.path)));
    entries
}

pub(crate) async fn build_resources(state: &AppState) -> Value {
    let pool = state.store.list_pool_slots().await;
    let devices = state
        .hub
        .device_cache
        .get_or_refresh(|| async {
            let tools = crate::app_runtime::mobile_tool_bins(&state.config);
            crate::workspace::discover_devices_with_tools(
                &state.store,
                &tools,
                crate::workspace::DEVICE_PROBE_TIMEOUT_MS,
            )
            .await
        })
        .await;
    let worktrees = build_worktree_inventory(state).await;
    let leased_slots = pool.iter().filter(|s| s.state == "leased").count();
    let dirty_worktrees = worktrees.iter().filter(|w| !w.clean).count();
    let orphan_worktrees = worktrees.iter().filter(|w| w.orphan).count();
    json!({
        "poolSlots": pool,
        "devices": devices,
        "worktrees": worktrees,
        "summary": {
            "poolTotal": pool.len(),
            "poolLeased": leased_slots,
            "devicesTotal": devices.len(),
            "worktreesTotal": worktrees.len(),
            "worktreesDirty": dirty_worktrees,
            "worktreesOrphan": orphan_worktrees,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    fn sample_task(id: &str, status: &str, archived_at: Option<i64>) -> TaskRecord {
        TaskRecord {
            id: id.into(),
            title: format!("Task {id}"),
            objective: format!("Goal for {id}"),
            status: status.into(),
            mode: "autonomy".into(),
            driver_kind: "omp-rpc".into(),
            cwd: "/tmp/repo".into(),
            effective_cwd: "/tmp/repo".into(),
            workspace_mode: "auto".into(),
            isolation_mode: "auto".into(),
            autonomy_profile: "A2".into(),
            verify_commands: vec![],
            protected_paths: vec![],
            budget_usd: Some(5.0),
            spent_usd: 1.0,
            attempt: 2,
            max_attempts: 4,
            thread_id: Some(format!("th-{id}")),
            active_run_id: None,
            pool_slot_id: None,
            parent_task_id: None,
            last_seq: 1,
            created_at: 1000,
            updated_at: 2000,
            failure_sig: String::new(),
            repeat_fail_count: 0,
            archived_at,
            model: None,
            reasoning_effort: None,
            plan_mode: false,
            plan_phase: None,
            worktree_repo_root: None,
            worktree_path: None,
            pr_provider: None,
            pr_url: None,
            pr_number: None,
            pr_head_sha: None,
            ci_status: None,
            forked_from_task_id: None,
            forked_from_checkpoint_id: None,
        }
    }

    fn sample_gate(id: &str, task_id: Option<&str>, kind: &str, risk: &str) -> GateRecord {
        GateRecord {
            id: id.into(),
            task_id: task_id.map(str::to_string),
            kind: kind.into(),
            status: "open".into(),
            title: format!("Gate {id}"),
            summary: "Needs review".into(),
            risk_class: risk.into(),
            action_digest: "digest-1".into(),
            choices: vec![],
            recommended: None,
            revision: 1,
            choice: None,
            created_at: 1500,
            resolved_at: None,
            is_secret: None,
            prefill: None,
            multiline: None,
        }
    }

    #[tokio::test]
    async fn device_cache_hits_within_ttl_and_refreshes_after_expiry() {
        let cache = DeviceCache::new(Duration::from_secs(15));
        let base = Instant::now();
        let offset_secs = Arc::new(AtomicU64::new(0));
        let probes = Arc::new(AtomicUsize::new(0));

        let clock = {
            let offset_secs = offset_secs.clone();
            move || base + Duration::from_secs(offset_secs.load(Ordering::SeqCst))
        };

        let make_dev = |name: &str| {
            vec![DeviceLease {
                device_id: format!("dev-{name}"),
                platform: "ios".into(),
                name: name.into(),
                state: "idle".into(),
                holder_task_id: None,
                lease_expires_at: None,
            }]
        };

        // Initial miss calls probe
        let d1 = cache
            .get_or_refresh_with(&clock, || {
                let probes = probes.clone();
                let res = make_dev("first");
                async move {
                    probes.fetch_add(1, Ordering::SeqCst);
                    res
                }
            })
            .await;
        assert_eq!(probes.load(Ordering::SeqCst), 1);
        assert_eq!(d1[0].name, "first");

        // At +10s (< 15s TTL), returns cached value without invoking probe
        offset_secs.store(10, Ordering::SeqCst);
        let d2 = cache
            .get_or_refresh_with(&clock, || {
                let probes = probes.clone();
                let res = make_dev("should-not-run");
                async move {
                    probes.fetch_add(1, Ordering::SeqCst);
                    res
                }
            })
            .await;
        assert_eq!(probes.load(Ordering::SeqCst), 1);
        assert_eq!(d2[0].name, "first");

        // At +15s (>= 15s TTL), cache expires and probe refreshes
        offset_secs.store(15, Ordering::SeqCst);
        let d3 = cache
            .get_or_refresh_with(&clock, || {
                let probes = probes.clone();
                let res = make_dev("refreshed");
                async move {
                    probes.fetch_add(1, Ordering::SeqCst);
                    res
                }
            })
            .await;
        assert_eq!(probes.load(Ordering::SeqCst), 2);
        assert_eq!(d3[0].name, "refreshed");
    }

    #[test]
    fn build_overview_from_snapshot_classifies_attention_and_computes_stats() {
        let snap = OverviewSnapshot {
            tasks: vec![
                sample_task("t-run", "running", None),
                sample_task("t-done", "done", None),
                sample_task("t-fail", "failed", None),
                sample_task("t-stag", "stagnated", None),
                sample_task("t-budget", "budget_exhausted", None),
                // Stagnated task that already has an open gate should not duplicate attention
                sample_task("t-gated", "stagnated", None),
                // Archived task should not be counted in stats or attention
                sample_task("t-arch", "stagnated", Some(1900)),
            ],
            open_gates: vec![
                sample_gate("g1", Some("t-gated"), "permission", "critical"),
                sample_gate("g2", None, "workflow_approval", "low"),
            ],
            cost_known_tasks: std::collections::HashSet::new(),
        };

        let ov = build_overview_from_snapshot(&snap, true, 9999);
        assert_eq!(ov["ts"], 9999);
        assert_eq!(ov["stats"]["activeTasks"], 1);
        assert_eq!(ov["stats"]["doneTasks"], 1);
        assert_eq!(ov["stats"]["failedTasks"], 1);
        assert_eq!(ov["stats"]["openGates"], 2);

        let items = ov["attention"]["items"].as_array().unwrap();
        assert_eq!(items.len(), 4);
        assert_eq!(items[0]["kind"], "gate");
        assert_eq!(items[0]["severity"], "critical");
        assert_eq!(items[1]["kind"], "workflow_approval");
        assert_eq!(items[1]["severity"], "medium");
        assert_eq!(items[2]["kind"], "stagnation");
        assert_eq!(items[2]["taskId"], "t-stag");
        assert_eq!(items[3]["kind"], "budget");
        assert_eq!(items[3]["taskId"], "t-budget");
    }

    #[test]
    fn build_mission_from_snapshot_projects_plan_runs_verification_and_bindings() {
        let task = sample_task("t-m1", "verifying", None);
        let snap = MissionSnapshot {
            task: task.clone(),
            hypotheses: vec![],
            decisions: vec![],
            work_units: vec![
                WorkUnitRecord {
                    id: "wu-2".into(),
                    task_id: task.id.clone(),
                    title: "Step 2".into(),
                    status: "pending".into(),
                    updated_at: 2,
                },
                WorkUnitRecord {
                    id: "wu-1".into(),
                    task_id: task.id.clone(),
                    title: "Step 1".into(),
                    status: "done".into(),
                    updated_at: 1,
                },
            ],
            verifications: vec![VerificationRecord {
                id: "v1".into(),
                task_id: task.id.clone(),
                run_id: Some("r1".into()),
                attempt: 2,
                status: "passed".into(),
                commands: vec!["cargo test".into()],
                tree_hash: "tree-abc".into(),
                baseline_tree_hash: "tree-000".into(),
                protected_violations: vec![],
                log_digest: json!({ "summary": "all green" }),
                log_artifact_id: None,
                created_at: 10,
            }],
            runs: vec![RunRecord {
                id: "r1".into(),
                task_id: task.id.clone(),
                attempt: 2,
                kind: "agent".into(),
                status: "done".into(),
                started_at: 1,
                ended_at: Some(2),
                exit_code: Some(0),
                failure_sig: String::new(),
                verify_status: Some("passed".into()),
                tree_hash: "tree-abc".into(),
                cost_usd: 0.2,
                tokens: 50,
                summary: "ok".into(),
                verification: None,
            }],
            open_gates: vec![],
            queued_steer_count: 3,
            checkpoints: vec![],
            child_open_gates: vec![],
            workflow_nodes: vec![],
            mobile_runs: vec![],
            total_tokens: 50,
            cost_known: true,
            context_used: Some(1200),
            context_size: Some(200_000),
        };

        let m = build_mission_from_snapshot(snap, true, true, true, 12345);
        assert_eq!(m["ts"], 12345);
        assert_eq!(m["phaseText"], "独立验收中");
        assert_eq!(m["isGitRepo"], true);
        assert_eq!(m["steerQueue"]["queuedCount"], 3);
        assert_eq!(m["steerQueue"]["turnInFlight"], true);
        assert_eq!(m["plan"][0]["id"], "wu-1");
        assert_eq!(m["plan"][1]["id"], "wu-2");
        assert_eq!(m["runs"][0]["verification"]["treeHash"], "tree-abc");
        assert_eq!(m["bindings"][0]["threadId"], "th-t-m1");
        assert_eq!(m["budget"]["totalTokens"], 50);
        assert_eq!(m["budget"]["costKnown"], true);
        assert_eq!(m["budget"]["contextUsed"], 1200);
        assert_eq!(m["budget"]["contextSize"], 200_000);
    }

    #[tokio::test]
    async fn launch_request_persists_model_and_reasoning_in_sqlite_overview_and_mission() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(&dir.path().join("model_rt.db"))
            .await
            .unwrap();
        let hub = std::sync::Arc::new(crate::hub::Hub::new());
        let store = crate::store::Store::new(db, hub);

        let req: LaunchRequest = serde_json::from_value(json!({
            "goal": "Investigate deadlock",
            "driverKind": "codex-acp",
            "model": "gpt-5.3-codex",
            "reasoningEffort": "high"
        }))
        .unwrap();
        let (created, _) = store.create_task(&req, "autonomy").await.unwrap();
        assert_eq!(created.model.as_deref(), Some("gpt-5.3-codex"));
        assert_eq!(created.reasoning_effort.as_deref(), Some("high"));

        let loaded = store.get_task(&created.id).await.unwrap().unwrap();
        assert_eq!(loaded.model.as_deref(), Some("gpt-5.3-codex"));
        assert_eq!(loaded.reasoning_effort.as_deref(), Some("high"));

        let ov_snap = store.get_overview_snapshot(20).await.unwrap();
        let ov = build_overview_from_snapshot(&ov_snap, true, 999);
        assert_eq!(ov["missions"][0]["model"], "gpt-5.3-codex");
        assert_eq!(ov["missions"][0]["reasoningEffort"], "high");

        let m_snap = store
            .get_mission_snapshot(&created.id)
            .await
            .unwrap()
            .unwrap();
        let mission = build_mission_from_snapshot(m_snap, false, false, true, 999);
        assert_eq!(mission["task"]["model"], "gpt-5.3-codex");
        assert_eq!(mission["task"]["reasoningEffort"], "high");

        // Leaving defaults ("default" / None) persists NULL
        let req_default: LaunchRequest = serde_json::from_value(json!({
            "goal": "Routine edit",
            "model": "default",
            "reasoningEffort": "   "
        }))
        .unwrap();
        let (created_def, _) = store.create_task(&req_default, "autonomy").await.unwrap();
        assert_eq!(created_def.model, None);
        assert_eq!(created_def.reasoning_effort, None);
    }
}
