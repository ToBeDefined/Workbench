use super::*;
use crate::supervisor::LoopCtx;

#[allow(clippy::too_many_arguments)]
pub(in crate::workflow) async fn schedule_ready_nodes(
    state: &Arc<LoopCtx>,
    task_id: &str,
    spec: &WorkflowSpec,
    rt: &Arc<crate::supervisor::TaskRuntime>,
    executor: &Arc<dyn WorkflowNodeExecutor>,
    out_tx: &mpsc::UnboundedSender<NodeOutcome>,
    base_cwd: &str,
    pctx: &ParentContext,
    max_parallel: usize,
    rows: &[Value],
    rows_dirty: &mut bool,
    status_map: &mut HashMap<String, (String, i64)>,
    running: &mut HashMap<String, RunningNode>,
    directives_md: &str,
    queued_attachments: &[crate::types::PromptAttachment],
    queued_steer_ids: &[String],
    delivered_steer_ids: &mut Vec<String>,
) -> bool {
    let mut created_open_gate = false;
    for n in &spec.nodes {
        if !is_node_ready_to_schedule(n, running.contains_key(&n.id), status_map) {
            continue;
        }
        let att = status_map.get(&n.id).map(|x| x.1).unwrap_or(0);

        if let Some(hook) =
            crate::workflow::handlers::NodeScheduleHookRegistry::default_registry().get(&n.kind)
        {
            let effect = hook
                .schedule(crate::workflow::handlers::NodeScheduleContext {
                    store: &state.store,
                    hub: &state.hub,
                    task_id,
                    node: n,
                    previous_attempt: att,
                    base_cwd,
                    parent_context: pctx,
                })
                .await;
            if effect.created_open_gate {
                created_open_gate = true;
            }
            if effect.rows_dirty {
                *rows_dirty = true;
            }
            if let Some((nid, status)) = effect.status {
                status_map.insert(nid, status);
            }
            continue;
        }

        if running.len() >= max_parallel {
            continue;
        }
        let target_cwd_s = match resolve_node_cwd(n.cwd.as_deref(), base_cwd) {
            Ok(p) => p.to_string_lossy().into_owned(),
            Err(e) => {
                let new_attempt = att + 1;
                state
                    .store
                    .repos
                    .workflows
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
                    .repos
                    .record_task_event(
                        task_id,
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
            .repos
            .workflows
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
        *rows_dirty = true;
        running.insert(
            n.id.clone(),
            RunningNode {
                target_cwd: target_cwd_s,
            },
        );

        let exec_c = executor.clone();
        let n_clone = n.clone();
        let bcwd = base_cwd.to_string();
        let pctx_c = pctx.clone();
        // 经 NodeHandler 注册表判断是否消费 steer，避免调度器硬编码节点 kind。
        let accepts_steer = crate::workflow::handlers::NodeHandlerRegistry::default_registry()
            .get(&n.kind)
            .is_some_and(|h| h.accepts_queued_steer());
        let (dirs_c, atts_c) =
            if accepts_steer && (!directives_md.is_empty() || !queued_attachments.is_empty()) {
                if delivered_steer_ids.is_empty() {
                    *delivered_steer_ids = queued_steer_ids.to_vec();
                }
                (directives_md.to_string(), queued_attachments.to_vec())
            } else {
                (String::new(), Vec::new())
            };
        let tx_c = out_tx.clone();
        let tid_c = task_id.to_string();
        let (node_cancel_tx, mut node_cancel_rx) = tokio::sync::watch::channel(false);
        rt.node_cancels.lock().insert(n.id.clone(), node_cancel_tx);
        let mut parent_cancel_rx = rt.cancel_tx.subscribe();
        let initial_cancel = rt.cancel_signal.load(Ordering::SeqCst);
        let eff_cancel = Arc::new(AtomicBool::new(initial_cancel));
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
                    attachments: atts_c,
                    parent_context: pctx_c,
                    cancel: eff_cancel,
                    cancel_rx: eff_cancel_rx,
                })
                .await;
            let _ = done_tx.send(());
            let _ = tx_c.send(out);
        });
    }
    created_open_gate
}
