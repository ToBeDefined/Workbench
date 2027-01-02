//! Declarative multi-node DAG workflow engine.
//! Runs as a dedicated Supervisor loop branch for mode="workflow": the parent task orchestrates
//! child agent tasks (with isolated workspaces & existing self-repair loops), shell command nodes
//! and mobile verification nodes in topological order with bounded parallelism.

mod executor;
mod gates;
mod scheduler;

use crate::AppState;
use crate::supervisor::Supervisor;
use crate::workspace::PreparedWorkspace;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::mpsc;
use workstation_application::workflow_policy::compute_parent_workflow_task_status;
use workstation_domain::TaskStatus;

use executor::WORKFLOW_LOOP_TICKS;
#[cfg(test)]
use executor::resolve_node_cwd;
pub use executor::{
    ActiveTimeoutClock, NodeExecutionFuture, NodeExecutionRequest, NodeOutcome, ParentContext,
    WorkflowNodeExecutor, WorkflowWakeupStats, reset_wakeup_stats, wakeup_stats,
};
use gates::{GateProcessOutcome, maybe_open_budget_gate, process_resolved_gates};
use scheduler::{
    CompletionCheck, DrainOutcome, RunningNode, drain_and_apply_outcomes,
    handle_workflow_cancellation, schedule_ready_nodes, sync_plan, try_complete_workflow,
};

pub use workstation_domain::{WorkflowNodeSpec, WorkflowSpec, default_graph_version};

pub use workstation_domain::{builtin_workflow, builtin_workflow_with_verify};

pub(crate) fn node_from_json(v: serde_json::Value) -> WorkflowNodeSpec {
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

pub use workstation_application::workflow_policy::{
    interpolate_text, merge_workflow_nodes_dtos, merge_workflow_nodes_with_children,
    node_kind_label,
};

pub use workstation_domain::downstream_closure;

const WORKFLOW_LOOP_FALLBACK_INTERVAL: Duration = Duration::from_secs(30);

async fn initialize_workflow_run(
    state: &Arc<AppState>,
    task_id: &str,
    base_cwd: &str,
    first_prompt: Option<&str>,
) -> anyhow::Result<
    Option<(
        crate::types::TaskRecord,
        Option<workstation_domain::MobileVerifySpec>,
        WorkflowSpec,
        i64,
    )>,
> {
    let task = state
        .store
        .get_task(task_id)
        .await
        .map_err(|e| anyhow::anyhow!(e.message))?
        .ok_or_else(|| anyhow::anyhow!("workflow task not found"))?;
    let parent_mobile = state.store.get_task_mobile_spec(task_id).await;

    if state.store.get_workflow_spec(task_id).await.is_none() {
        let s = builtin_workflow_with_verify(
            first_prompt.unwrap_or(&task.objective),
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
            .transition_task_status(task_id, TaskStatus::Failed, None)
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
        return Ok(None);
    }

    // Initialize rows ONLY for nodes that do not yet have a runtime row: never reset done/skipped/waiting_gate.
    ensure_spec_node_rows(state, task_id, &initial_spec).await;
    let rows_sync = state.store.list_workflow_nodes(task_id).await;
    sync_plan(&state.store, task_id, &initial_spec, &rows_sync).await;
    state
        .store
        .transition_task_status(task_id, TaskStatus::Running, None)
        .await
        .ok();
    let initial_gv = state.store.get_workflow_graph_version(task_id).await;
    state
        .store
        .append_event(
            Some(task_id.to_string()),
            None,
            "workflow_started",
            json!({
                "name": initial_spec.name,
                "nodeCount": initial_spec.nodes.len(),
                "graphVersion": initial_gv,
                "integrationCwd": base_cwd
            }),
        )
        .await
        .ok();
    Ok(Some((task, parent_mobile, initial_spec, initial_gv)))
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
    let base_cwd = ws_ref.effective_cwd.clone();
    let Some((task, parent_mobile, initial_spec, initial_gv)) =
        initialize_workflow_run(state, task_id, &base_cwd, first_prompt.as_deref()).await?
    else {
        return Ok(());
    };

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
        rt.clear_pending_restart();

        if rt.flags.cancel_requested.load(Ordering::SeqCst)
            || rt.cancel_signal.load(Ordering::SeqCst)
        {
            handle_workflow_cancellation(state, task_id, rt).await;
            return Ok(());
        }

        if !refresh_cached_spec(
            state,
            task_id,
            &mut cached_graph_version,
            &mut cached_spec,
            &mut cached_spec_by_id,
        )
        .await
        {
            return Ok(());
        }
        let spec = &cached_spec;
        let spec_by_id = &cached_spec_by_id;

        // Insert DB rows for newly added spec nodes without touching existing statuses.
        let (mut rows, mut rows_dirty) = ensure_spec_node_rows(state, task_id, spec).await;

        if matches!(
            drain_and_apply_outcomes(
                state,
                task_id,
                spec,
                spec_by_id,
                rt,
                &mut running,
                &mut pending_outcome,
                &mut out_rx,
                &mut rows,
                &mut rows_dirty,
            )
            .await,
            DrainOutcome::TerminatedFailed
        ) {
            return Ok(());
        }

        match process_resolved_gates(
            state,
            task_id,
            spec,
            spec_by_id,
            rt,
            &mut rows,
            &mut rows_dirty,
        )
        .await
        {
            GateProcessOutcome::Continue => {}
            GateProcessOutcome::AbortRequested => continue 'wf_loop,
            GateProcessOutcome::TerminatedFailed => return Ok(()),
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
        let mut status_map: HashMap<String, (String, i64)> = rows
            .iter()
            .map(|r| {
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
                (id, (st, att))
            })
            .collect();

        let open_parent_gates = state
            .store
            .list_gates(Some("open".into()), Some(task_id.to_string()), 200)
            .await
            .unwrap_or_default();
        if let Some(pt) = &parent_task_now
            && let Some(next_status) =
                compute_parent_workflow_task_status(&pt.status, !open_parent_gates.is_empty())
        {
            state
                .store
                .transition_task_status(task_id, next_status, None)
                .await
                .ok();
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
        let (budget_exceeded, mut created_open_gate) = maybe_open_budget_gate(
            state,
            task_id,
            parent_task_now.as_ref(),
            child_spent,
            &open_parent_gates,
        )
        .await;

        // Peek queued directives WITHOUT consuming them in DB. Only mark consumed once an agent node
        // is actually spawned with the directive text/attachments embedded in its prompt.
        let queued_steer = state.store.peek_queued_steer_items(task_id, 20).await;
        let mut directives_lines: Vec<String> = Vec::new();
        let mut queued_attachments: Vec<crate::types::PromptAttachment> = Vec::new();
        let mut queued_steer_ids: Vec<String> = Vec::new();
        for item in &queued_steer {
            let has_text = !item.text.trim().is_empty();
            let has_atts = !item.attachments.is_empty();
            if has_text || has_atts {
                if has_text {
                    directives_lines.push(item.text.trim().to_string());
                }
                if has_atts {
                    queued_attachments.extend(item.attachments.clone());
                }
                queued_steer_ids.push(item.id.clone());
            }
        }
        let directives_md = directives_lines.join("\n\n");
        let mut delivered_steer_ids: Vec<String> = Vec::new();

        let pctx = build_parent_context(
            parent_task_now.as_ref(),
            &parent_mobile,
            &task.objective,
            &base_cwd,
        );

        if !budget_exceeded {
            created_open_gate |= schedule_ready_nodes(
                state,
                task_id,
                spec,
                rt,
                &executor,
                &out_tx,
                &base_cwd,
                &pctx,
                max_parallel,
                &rows,
                &mut rows_dirty,
                &mut status_map,
                &mut running,
                &directives_md,
                &queued_attachments,
                &queued_steer_ids,
                &mut delivered_steer_ids,
            )
            .await;
        }

        if !delivered_steer_ids.is_empty() {
            state
                .store
                .consume_steer_ids(&delivered_steer_ids)
                .await
                .ok();
        }

        if rows_dirty {
            rows = state.store.list_workflow_nodes(task_id).await;
        }
        let has_open_now = !open_parent_gates.is_empty() || created_open_gate;
        match try_complete_workflow(
            state,
            task_id,
            spec,
            &rows,
            running.len(),
            has_open_now,
            cached_graph_version,
            rt,
        )
        .await
        {
            CompletionCheck::Completed => return Ok(()),
            CompletionCheck::NeedsReloop => continue 'wf_loop,
            CompletionCheck::InProgress => {}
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

async fn ensure_spec_node_rows(
    state: &Arc<AppState>,
    task_id: &str,
    spec: &WorkflowSpec,
) -> (Vec<Value>, bool) {
    let rows = state.store.list_workflow_nodes(task_id).await;
    let mut dirty = false;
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
            dirty = true;
        }
    }
    (rows, dirty)
}

async fn refresh_cached_spec(
    state: &Arc<AppState>,
    task_id: &str,
    cached_graph_version: &mut i64,
    cached_spec: &mut WorkflowSpec,
    cached_spec_by_id: &mut HashMap<String, WorkflowNodeSpec>,
) -> bool {
    let cur_gv = state.store.get_workflow_graph_version(task_id).await;
    if cur_gv == *cached_graph_version {
        return true;
    }
    let Some(new_spec) = load_spec(state, task_id).await else {
        state
            .store
            .transition_task_status(task_id, TaskStatus::Failed, None)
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
        return false;
    };
    if let Err(e) = validate_dag(&new_spec) {
        state
            .store
            .transition_task_status(task_id, TaskStatus::Failed, None)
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
        return false;
    }
    *cached_spec_by_id = new_spec
        .nodes
        .iter()
        .map(|n| (n.id.clone(), n.clone()))
        .collect();
    *cached_spec = new_spec;
    *cached_graph_version = cur_gv;
    true
}

fn build_parent_context(
    parent_task_now: Option<&crate::types::TaskRecord>,
    parent_mobile: &Option<workstation_domain::MobileVerifySpec>,
    fallback_objective: &str,
    base_cwd: &str,
) -> ParentContext {
    ParentContext {
        verify_commands: parent_task_now
            .map(|t| t.verify_commands.clone())
            .unwrap_or_default(),
        protected_paths: parent_task_now
            .map(|t| t.protected_paths.clone())
            .unwrap_or_default(),
        autonomy_profile: parent_task_now
            .map(|t| t.autonomy_profile.clone())
            .unwrap_or_else(|| "A2".into()),
        driver_kind: parent_task_now
            .map(|t| t.driver_kind.clone())
            .unwrap_or_else(|| "omp-rpc".into()),
        max_attempts: parent_task_now.map(|t| t.max_attempts).unwrap_or(4),
        mobile: parent_mobile.clone(),
        objective: parent_task_now
            .map(|t| t.objective.clone())
            .unwrap_or_else(|| fallback_objective.to_string()),
        base_cwd: base_cwd.to_string(),
    }
}

async fn load_spec(state: &Arc<AppState>, task_id: &str) -> Option<WorkflowSpec> {
    state
        .store
        .get_workflow_spec(task_id)
        .await
        .and_then(|v| serde_json::from_value::<WorkflowSpec>(v).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervisor::test_support::{create_test_task, make_test_state_with};
    use std::sync::atomic::AtomicBool;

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
        push_rx: &mut tokio::sync::broadcast::Receiver<Arc<(String, Value)>>,
        task_id: &str,
        reason: &str,
    ) {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                match push_rx.recv().await {
                    Ok(item)
                        if item.0 == "overview"
                            && item.1.get("reason").and_then(Value::as_str) == Some(reason)
                            && item.1.get("taskId").and_then(Value::as_str) == Some(task_id) =>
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
