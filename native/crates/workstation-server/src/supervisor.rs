use crate::AppState;
use crate::capsule;
use crate::drivers::{self, AgentEvent, DriverHandle, SpawnDriverSpec, UiResponder};
use crate::policy;
use crate::store::Store;
use crate::types::*;
use crate::verify;
use crate::workspace::{self, PreparedWorkspace};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::sync::{Mutex, broadcast};

pub struct RuntimeFlags {
    pub turn_in_flight: AtomicBool,
    pub loop_running: AtomicBool,
    pub cancel_requested: AtomicBool,
    pub interrupt_requested: AtomicBool,
    pub rewind_requested: AtomicBool,
}

pub struct TaskRuntime {
    pub task_id: String,
    pub flags: Arc<RuntimeFlags>,
    pub driver: Mutex<Option<DriverHandle>>,
    pub workspace: parking_lot::Mutex<Option<PreparedWorkspace>>,
    pub allowed_signatures: parking_lot::Mutex<HashSet<String>>,
    pub cancel_signal: Arc<AtomicBool>,
    pub wf_notify: tokio::sync::Notify,
    pub node_cancels: parking_lot::Mutex<HashMap<String, Arc<AtomicBool>>>,
}

struct LoopGuard {
    flag: Arc<RuntimeFlags>,
}
impl Drop for LoopGuard {
    fn drop(&mut self) {
        self.flag.loop_running.store(false, Ordering::SeqCst);
    }
}

pub struct Supervisor {
    pub runtimes: Mutex<HashMap<String, Arc<TaskRuntime>>>,
    pub gate_tx: broadcast::Sender<GateRecord>,
    pub home: PathBuf,
    pub default_omp_bin: Option<String>,
    pub driver_env_extra: std::sync::Mutex<HashMap<String, String>>,
    pub local_trusted_tasks: std::sync::Mutex<std::collections::HashSet<String>>,
    pub gate_timeout_ms: u64,
    pub checkpoint_retention_limit: AtomicUsize,
}

impl Supervisor {
    pub fn new(home: PathBuf, default_omp_bin: Option<String>) -> Self {
        let (gate_tx, _) = broadcast::channel(4096);
        let default_retention = std::env::var("WORKSTATION_CHECKPOINT_RETENTION")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(50);
        Self {
            runtimes: Mutex::new(HashMap::new()),
            gate_tx,
            home,
            default_omp_bin,
            driver_env_extra: std::sync::Mutex::new(HashMap::new()),
            local_trusted_tasks: std::sync::Mutex::new(std::collections::HashSet::new()),
            gate_timeout_ms: 15 * 60_000,
            checkpoint_retention_limit: AtomicUsize::new(default_retention),
        }
    }

    pub fn authorize_local_task(&self, task_id: &str) {
        self.local_trusted_tasks
            .lock()
            .unwrap()
            .insert(task_id.to_string());
    }

    pub fn is_local_trusted(&self, task_id: &str) -> bool {
        self.local_trusted_tasks.lock().unwrap().contains(task_id)
    }

    pub fn effective_verify_policy_profile<'a>(
        &self,
        task_id: &str,
        task_profile: &'a str,
    ) -> &'a str {
        if self.is_local_trusted(task_id) && policy::autonomy_rank(task_profile) < 3 {
            "A3"
        } else {
            task_profile
        }
    }

    pub fn set_checkpoint_retention_limit(&self, limit: usize) {
        self.checkpoint_retention_limit
            .store(limit.max(1), Ordering::SeqCst);
    }

    pub fn notify_gate_resolved(&self, gate: GateRecord) {
        let _ = self.gate_tx.send(gate);
    }

    pub async fn is_turn_in_flight(&self, task_id: &str) -> bool {
        let map = self.runtimes.lock().await;
        map.get(task_id)
            .map(|r| {
                r.flags.turn_in_flight.load(Ordering::SeqCst)
                    || r.flags.loop_running.load(Ordering::SeqCst)
            })
            .unwrap_or(false)
    }

    pub async fn get_or_create_rt(&self, task_id: &str) -> Arc<TaskRuntime> {
        let mut map = self.runtimes.lock().await;
        if let Some(r) = map.get(task_id) {
            return r.clone();
        }
        let rt = Arc::new(TaskRuntime {
            task_id: task_id.to_string(),
            flags: Arc::new(RuntimeFlags {
                turn_in_flight: AtomicBool::new(false),
                loop_running: AtomicBool::new(false),
                cancel_requested: AtomicBool::new(false),
                interrupt_requested: AtomicBool::new(false),
                rewind_requested: AtomicBool::new(false),
            }),
            driver: Mutex::new(None),
            workspace: parking_lot::Mutex::new(None),
            allowed_signatures: parking_lot::Mutex::new(HashSet::new()),
            cancel_signal: Arc::new(AtomicBool::new(false)),
            wf_notify: tokio::sync::Notify::new(),
            node_cancels: parking_lot::Mutex::new(HashMap::new()),
        });
        map.insert(task_id.to_string(), rt.clone());
        rt
    }

    pub async fn spawn_loop(
        self: &Arc<Self>,
        state: Arc<AppState>,
        task_id: &str,
        first_prompt: Option<String>,
    ) -> RpcResult<bool> {
        let rt = self.get_or_create_rt(task_id).await;
        if rt
            .flags
            .loop_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(false);
        }
        rt.flags.cancel_requested.store(false, Ordering::SeqCst);
        rt.cancel_signal.store(false, Ordering::SeqCst);
        rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
        rt.flags.rewind_requested.store(false, Ordering::SeqCst);
        let s = self.clone();
        let tid = task_id.to_string();
        let rt_c = rt.clone();
        tokio::spawn(async move {
            let _guard = LoopGuard {
                flag: rt.flags.clone(),
            };
            if let Err(e) = s
                .run_loop(state.clone(), tid.clone(), rt_c.clone(), first_prompt)
                .await
            {
                let msg = e.to_string();
                tracing_eprintln(&format!("task loop error: {}", msg));
                if let Ok(Some(cur)) = state.store.get_task(&tid).await
                    && !matches!(cur.status.as_str(), "done" | "cancelled")
                {
                    state
                        .store
                        .patch_task(
                            &tid,
                            json!({ "status": "failed", "activeRunId": Value::Null }),
                        )
                        .await
                        .ok();
                    state
                        .store
                        .append_event(
                            Some(tid.clone()),
                            None,
                            "task_failed",
                            json!({ "error": msg }),
                        )
                        .await
                        .ok();
                    state.hub.publish_push(
                        "overview",
                        json!({ "reason": "task_failed", "taskId": tid }),
                    );
                }
                let ws_opt = {
                    let mut g = rt_c.workspace.lock();
                    g.take()
                };
                if let Some(ws) = ws_opt {
                    workspace::release_workspace(&state.store, &ws, &tid, false).await;
                }
            }
        });
        Ok(true)
    }

    async fn ensure_driver(&self, task: &TaskRecord, rt: &TaskRuntime) -> RpcResult<DriverHandle> {
        let mut slot = rt.driver.lock().await;
        if slot.is_some() {
            return Ok(slot.take().unwrap());
        }
        drop(slot);

        let resume_id = if task.thread_id.is_some() && task.attempt == 0 {
            None
        } else {
            task.thread_id.clone()
        };
        let allow_custom = self.is_local_trusted(&task.id);
        if !allow_custom && !drivers::is_allowlisted_driver_kind(&task.driver_kind) {
            return Err(RpcError::forbidden(format!(
                "driverKind '{}' is not permitted for non-local tasks (requires auth.full)",
                task.driver_kind
            ))
            .with_reason("driver_kind_not_allowed"));
        }
        let task_cmd_override: Option<String> = if allow_custom {
            self.driver_env_extra
                .lock()
                .unwrap()
                .get(&format!("__task_driver:{}", task.id))
                .cloned()
        } else {
            None
        };
        let driver_cmd = if task.driver_kind == "omp-rpc" && task_cmd_override.is_some() {
            task_cmd_override.clone()
        } else if task.driver_kind.starts_with("acp") {
            if allow_custom {
                let task_acp = self
                    .driver_env_extra
                    .lock()
                    .unwrap()
                    .get(&format!("__task_acp:{}", task.id))
                    .cloned();
                let suffix = task
                    .driver_kind
                    .strip_prefix("acp:")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty() && s != "acp" && s != "acp-v1");
                task_acp
                    .or(suffix)
                    .or_else(|| Some("claude-code-acp".into()))
            } else {
                Some("claude-code-acp".into())
            }
        } else {
            self.default_omp_bin.clone()
        };
        let env_extra: HashMap<String, String> = {
            let guard = self.driver_env_extra.lock().unwrap();
            guard
                .iter()
                .filter(|(k, _)| {
                    k.starts_with("WORKSTATION_FAKE_")
                        || k.starts_with("WORKSTATION_TEST_")
                        || !k.starts_with("__")
                })
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };
        let spec = SpawnDriverSpec {
            driver_kind: if task.driver_kind.starts_with("acp") {
                "acp".into()
            } else {
                "omp-rpc".into()
            },
            cwd: task.effective_cwd.clone(),
            session_dir: self
                .home
                .join("omp-sessions")
                .to_string_lossy()
                .into_owned(),
            resume_thread_id: resume_id,
            model: None,
            autonomy_profile: task.autonomy_profile.clone(),
            budget_usd: task.budget_usd,
            max_time: None,
            driver_command: driver_cmd,
            env_extra,
            allow_custom_binary: allow_custom,
            server_default_omp: self.default_omp_bin.clone(),
        };
        drivers::spawn_driver(&spec, &self.home).await
    }

    async fn run_loop(
        &self,
        state: Arc<AppState>,
        task_id: String,
        rt: Arc<TaskRuntime>,
        first_prompt: Option<String>,
    ) -> anyhow::Result<()> {
        let mut task = self.store_task(&state.store, &task_id).await?;
        let mut ws = rt.workspace.lock().clone();

        if ws.is_none() {
            // Workspace acquisition with polite lease queueing for in-place mutual exclusion
            let deadline = now_ms() + 10 * 60_000;
            let mut attempt_wait = 0;
            let prepared = loop {
                if rt.flags.cancel_requested.load(Ordering::SeqCst) {
                    return Ok(());
                }
                match workspace::prepare_workspace(&state.store, &task, &self.home).await {
                    Ok(p) => break p,
                    Err(e) if e.code == "WORKSPACE_BUSY" && task.isolation_mode != "pool" => {
                        if now_ms() > deadline {
                            return Err(anyhow::anyhow!("workspace lease wait timed out"));
                        }
                        attempt_wait += 1;
                        if attempt_wait == 1 {
                            state
                                .store
                                .patch_task(&task_id, json!({ "status": "queued_lease" }))
                                .await
                                .ok();
                            state
                                .store
                                .append_event(
                                    Some(task_id.clone()),
                                    None,
                                    "workspace_lease_queued",
                                    json!({ "reason": e.message }),
                                )
                                .await
                                .ok();
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
                        task = self.store_task(&state.store, &task_id).await?;
                    }
                    Err(e) if e.code == "WORKSPACE_BUSY" => {
                        // pool mode also queues briefly then opens pool_exhausted gate if still unavailable
                        if now_ms() > deadline.min(now_ms() + 10_000) && attempt_wait > 0 {
                            state
                                .store
                                .patch_task(&task_id, json!({ "status": "stagnated" }))
                                .await
                                .ok();
                            let (g, _) = state
                                .store
                                .create_gate(
                                    Some(task_id.clone()),
                                    "pool_exhausted",
                                    "目录池槽位已全部占用",
                                    &e.message,
                                    "medium",
                                    &json!({ "kind": "pool_exhausted" }),
                                    vec![
                                        GateChoice {
                                            id: "retry_pool".into(),
                                            label: "重试分配槽位".into(),
                                        },
                                        GateChoice {
                                            id: "abort".into(),
                                            label: "终止任务".into(),
                                        },
                                    ],
                                    Some("retry_pool".into()),
                                    json!({}),
                                    None,
                                )
                                .await?;
                            let _ = g;
                            state
                                .hub
                                .publish_push("overview", json!({ "reason": "pool_exhausted" }));
                            return Ok(());
                        }
                        attempt_wait += 1;
                        tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
                    }
                    Err(e) => {
                        state
                            .store
                            .patch_task(&task_id, json!({ "status": "failed" }))
                            .await
                            .ok();
                        state
                            .store
                            .append_event(
                                Some(task_id.clone()),
                                None,
                                "workspace_failed",
                                json!({ "error": e.message }),
                            )
                            .await
                            .ok();
                        return Ok(());
                    }
                }
            };
            state
                .store
                .patch_task(
                    &task_id,
                    json!({ "effectiveCwd": prepared.effective_cwd, "status": "ready" }),
                )
                .await
                .ok();
            state.store.append_event(Some(task_id.clone()), None, "workspace_prepared", json!({ "mode": prepared.workspace_mode, "effectiveCwd": prepared.effective_cwd, "poolSlotId": prepared.pool_slot_id })).await.ok();
            *rt.workspace.lock() = Some(prepared);
            ws = rt.workspace.lock().clone();
        }
        let ws_ref = ws.clone().unwrap();

        // Lease renewal heartbeat while loop active
        let hb_stop = Arc::new(AtomicBool::new(false));
        {
            let hb_s = state.store.clone();
            let hb_ws = ws_ref.clone();
            let hb_tid = task_id.clone();
            let hb_flag = hb_stop.clone();
            tokio::spawn(async move {
                while !hb_flag.load(Ordering::SeqCst) {
                    workspace::renew_workspace_lease(&hb_s, &hb_ws, &hb_tid).await;
                    for _ in 0..60 {
                        if hb_flag.load(Ordering::SeqCst) {
                            return;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
                    }
                }
            });
        }

        if task.mode == "workflow" {
            let wf_res = crate::workflow::run_workflow_loop(
                self,
                &state,
                &task_id,
                &rt,
                &ws_ref,
                first_prompt,
            )
            .await;
            hb_stop.store(true, Ordering::SeqCst);
            let final_st = state
                .store
                .get_task(&task_id)
                .await
                .ok()
                .flatten()
                .map(|t| t.status)
                .unwrap_or_default();
            if matches!(final_st.as_str(), "done" | "cancelled" | "failed") {
                workspace::release_workspace(&state.store, &ws_ref, &task_id, final_st == "done")
                    .await;
                *rt.workspace.lock() = None;
            }
            return wf_res;
        }

        // Seed initial plan work units from acceptance criteria if none exist
        let existing_wus = state
            .store
            .list_work_units(&task_id)
            .await
            .unwrap_or_default();
        if existing_wus.is_empty() {
            let criteria = state.acceptance_criteria(&task_id).await;
            if !criteria.is_empty() {
                for (i, c) in criteria.iter().take(10).enumerate() {
                    state
                        .store
                        .upsert_work_unit(
                            &task_id,
                            &format!("wu_{}_{}", short6(&task_id), i),
                            c,
                            "pending",
                        )
                        .await
                        .ok();
                }
            } else {
                for (i, title) in ["理解与设计", "代码实现", "独立验证与交付"]
                    .iter()
                    .enumerate()
                {
                    state
                        .store
                        .upsert_work_unit(
                            &task_id,
                            &format!("wu_{}_{}", short6(&task_id), i),
                            title,
                            if i == 0 { "running" } else { "pending" },
                        )
                        .await
                        .ok();
                }
            }
        }

        let mut next_prompt = first_prompt.unwrap_or_else(|| task.objective.clone());
        let mut repair_evidence: Option<String> = None;
        let mut prev_failed_tree = String::new();
        let mut last_failed_sig = task.failure_sig.clone();
        let mut repeat_fail = task.repeat_fail_count;
        let mut attempt = task.attempt;

        'outer: loop {
            if rt.flags.cancel_requested.load(Ordering::SeqCst) {
                state
                    .store
                    .update_task_status(&task_id, "cancelled", Some("task_cancelled"))
                    .await
                    .ok();
                break 'outer;
            }
            if rt.flags.rewind_requested.load(Ordering::SeqCst) {
                break 'outer;
            }

            'turn: loop {
                if rt.flags.cancel_requested.load(Ordering::SeqCst) {
                    state
                        .store
                        .update_task_status(&task_id, "cancelled", Some("task_cancelled"))
                        .await
                        .ok();
                    break 'outer;
                }
                if rt.flags.rewind_requested.load(Ordering::SeqCst) {
                    break 'outer;
                }

                let steers = state
                    .store
                    .drain_queued_steer(&task_id, 30)
                    .await
                    .unwrap_or_default();
                let (non_interrupt, interrupt_items): (Vec<_>, Vec<_>) = steers
                    .into_iter()
                    .partition(|(_, txt)| !txt.starts_with("__INTERRUPT__"));
                let interrupt_texts: Vec<String> = interrupt_items
                    .into_iter()
                    .map(|(id, txt)| {
                        let _ = id;
                        txt.trim_start_matches("__INTERRUPT__").to_string()
                    })
                    .collect();
                let normal_texts: Vec<String> = non_interrupt.into_iter().map(|(_, t)| t).collect();

                if attempt > 0
                    && normal_texts.is_empty()
                    && let Some(max_a) = state.max_attempts(&state.store, &task_id).await
                    && attempt >= max_a
                {
                    state
                        .store
                        .patch_task(&task_id, json!({ "status": "budget_exhausted" }))
                        .await
                        .ok();
                    state
                        .store
                        .create_gate(
                            Some(task_id.clone()),
                            "budget",
                            "自动修复轮次已达上限",
                            &format!(
                                "已连续尝试 {} 轮仍未通过验收，是否追加预算轮次或终止？",
                                attempt
                            ),
                            "medium",
                            &json!({ "kind": "max_attempts", "attempt": attempt }),
                            vec![
                                GateChoice {
                                    id: "continue_more".into(),
                                    label: "追加轮次继续自修复".into(),
                                },
                                GateChoice {
                                    id: "abort".into(),
                                    label: "终止任务".into(),
                                },
                            ],
                            Some("abort".into()),
                            json!({}),
                            None,
                        )
                        .await
                        .ok();
                    state
                        .hub
                        .publish_push("overview", json!({ "reason": "budget" }));
                    break 'outer;
                }

                attempt += 1;
                state.store.patch_task(&task_id, json!({ "status": if attempt > 1 { "repairing" } else { "running" }, "attempt": attempt, "activeRunId": Value::Null })).await.ok();

                // Build prompt for this turn
                let prompt_text = if !interrupt_texts.is_empty() {
                    format!(
                        "用户要求打断重来。请立即按以下最新指令调整实现（不要继续旧方向）：\n{}",
                        interrupt_texts.join("\n")
                    )
                } else if !normal_texts.is_empty() {
                    if let Some(ev) = &repair_evidence {
                        format!(
                            "用户插话指令（优先遵守）：\n{}\n\n当前仍有待通过的独立验收信息供参考：\n{}",
                            normal_texts.join("\n\n"),
                            truncate_chars(ev, 2000)
                        )
                    } else {
                        normal_texts.join("\n\n")
                    }
                } else if let Some(ev) = &repair_evidence {
                    build_repair_prompt(&task.objective, ev)
                } else {
                    next_prompt.clone()
                };

                let eff_cwd = state
                    .store
                    .get_task(&task_id)
                    .await
                    .ok()
                    .flatten()
                    .map(|t| t.effective_cwd)
                    .unwrap_or_else(|| ws_ref.effective_cwd.clone());
                let (base_tree, _) = verify::tree_hash_of(std::path::Path::new(&eff_cwd));
                let cur_prot = self
                    .store_task(&state.store, &task_id)
                    .await
                    .map(|t| t.protected_paths)
                    .unwrap_or_else(|_| task.protected_paths.clone());
                let prot_snap =
                    verify::snapshot_protected(std::path::Path::new(&eff_cwd), &cur_prot);

                let run_id = new_id("run");
                state
                    .store
                    .insert_run(&run_id, &task_id, attempt, "agent_turn", "running")
                    .await
                    .ok();
                if let Ok(Some((tree_oid, ref_name))) = crate::gitops::create_checkpoint_snapshot(
                    std::path::Path::new(&eff_cwd),
                    &self.home,
                    &task_id,
                    &run_id,
                )
                .await
                {
                    let cp = CheckpointRecord {
                        id: new_id("chk"),
                        task_id: task_id.clone(),
                        run_id: run_id.clone(),
                        attempt,
                        tree_oid,
                        tree_hash: base_tree.clone(),
                        ref_name,
                        created_at: now_ms(),
                    };
                    if state.store.insert_checkpoint(&cp).await.is_ok() {
                        let keep = self
                            .checkpoint_retention_limit
                            .load(Ordering::SeqCst)
                            .max(1);
                        if let Ok(pruned) = state.store.prune_old_checkpoints(&task_id, keep).await
                        {
                            for old in pruned {
                                crate::gitops::delete_checkpoint_ref(
                                    std::path::Path::new(&eff_cwd),
                                    &old.ref_name,
                                )
                                .await;
                            }
                        }
                    }
                }
                state.store.patch_task(&task_id, json!({ "activeRunId": run_id, "status": if attempt > 1 { "repairing" } else { "running" } })).await.ok();
                state.hub.publish_push(
                    "overview",
                    json!({ "reason": "turn_started", "taskId": task_id }),
                );

                // Ensure live driver
                let mut handle = match self
                    .ensure_driver(&self.store_task(&state.store, &task_id).await?, &rt)
                    .await
                {
                    Ok(h) => h,
                    Err(e) => {
                        state
                            .store
                            .finish_run(
                                &run_id,
                                "failed",
                                Some(1),
                                &e.message,
                                &base_tree,
                                "driver_spawn_failed",
                                None,
                                0.0,
                            )
                            .await
                            .ok();
                        state
                            .store
                            .create_gate(
                                Some(task_id.clone()),
                                "infra_paused",
                                "Agent 进程启动失败",
                                &e.message,
                                "high",
                                &json!({ "kind": "infra", "error": e.message }),
                                vec![
                                    GateChoice {
                                        id: "retry_launch".into(),
                                        label: "重试启动".into(),
                                    },
                                    GateChoice {
                                        id: "abort".into(),
                                        label: "终止任务".into(),
                                    },
                                ],
                                Some("retry_launch".into()),
                                json!({}),
                                None,
                            )
                            .await
                            .ok();
                        state
                            .hub
                            .publish_push("overview", json!({ "reason": "infra_paused" }));
                        break 'outer;
                    }
                };

                if !handle.thread_id.is_empty()
                    && task.thread_id.as_deref() != Some(handle.thread_id.as_str())
                {
                    state
                        .store
                        .patch_task(&task_id, json!({ "threadId": handle.thread_id }))
                        .await
                        .ok();
                }

                let native_pid = new_id("omp_p");
                if let Err(e) = handle.prompt(&native_pid, &prompt_text).await {
                    rt.driver.lock().await.take();
                    state
                        .store
                        .finish_run(
                            &run_id,
                            "failed",
                            Some(1),
                            &e.message,
                            &base_tree,
                            "prompt_rejected",
                            None,
                            0.0,
                        )
                        .await
                        .ok();
                    repair_evidence = Some(format!(
                        "上一轮 prompt 发送失败：{}，请检查环境后重试。",
                        e.message
                    ));
                    tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
                    continue 'turn;
                }

                rt.flags.turn_in_flight.store(true, Ordering::SeqCst);
                state
                    .store
                    .upsert_work_unit(
                        &task_id,
                        &format!("wu_{}_0", short6(&task_id)),
                        "理解与设计",
                        "done",
                    )
                    .await
                    .ok();
                state
                    .store
                    .upsert_work_unit(
                        &task_id,
                        &format!("wu_{}_1", short6(&task_id)),
                        "代码实现",
                        "running",
                    )
                    .await
                    .ok();

                let pump_res = self
                    .pump_turn(&state, &task_id, &run_id, &mut handle, &rt)
                    .await;
                rt.flags.turn_in_flight.store(false, Ordering::SeqCst);
                if rt.flags.cancel_requested.load(Ordering::SeqCst)
                    && !matches!(pump_res.outcome, PumpOutcome::Cancelled)
                {
                    handle.close();
                    state
                        .store
                        .finish_run(
                            &run_id,
                            "cancelled",
                            None,
                            "cancelled by user",
                            &base_tree,
                            "",
                            None,
                            0.0,
                        )
                        .await
                        .ok();
                    state
                        .store
                        .update_task_status(&task_id, "cancelled", Some("task_cancelled"))
                        .await
                        .ok();
                    self.cancel_task_open_gates(&state, &task_id).await;
                    workspace::release_workspace(&state.store, &ws_ref, &task_id, false).await;
                    *rt.workspace.lock() = None;
                    *rt.driver.lock().await = None;
                    hb_stop.store(true, Ordering::SeqCst);
                    return Ok(());
                }

                match &pump_res.outcome {
                    PumpOutcome::DriverDied { reason } => {
                        rt.driver.lock().await.take();
                        state
                            .store
                            .finish_run(
                                &run_id,
                                "failed",
                                Some(1),
                                reason,
                                &base_tree,
                                "driver_exited",
                                None,
                                0.0,
                            )
                            .await
                            .ok();
                        repair_evidence = Some(format!(
                            "Agent 进程异常退出（将自动重建会话并附带交接胶囊重试）：{}",
                            reason
                        ));
                        attempt = attempt.max(1);
                        next_prompt = build_repair_prompt(
                            &task.objective,
                            repair_evidence.as_deref().unwrap_or(""),
                        );
                        continue 'turn;
                    }
                    PumpOutcome::Cancelled => {
                        handle.close();
                        state
                            .store
                            .finish_run(
                                &run_id,
                                "cancelled",
                                None,
                                "cancelled by user",
                                &base_tree,
                                "",
                                None,
                                0.0,
                            )
                            .await
                            .ok();
                        state
                            .store
                            .update_task_status(&task_id, "cancelled", Some("task_cancelled"))
                            .await
                            .ok();
                        *rt.driver.lock().await = None;
                        workspace::release_workspace(&state.store, &ws_ref, &task_id, false).await;
                        *rt.workspace.lock() = None;
                        hb_stop.store(true, Ordering::SeqCst);
                        return Ok(());
                    }
                    PumpOutcome::Interrupted => {
                        state
                            .store
                            .finish_run(
                                &run_id,
                                "cancelled",
                                None,
                                "interrupted for new steer",
                                &base_tree,
                                "",
                                None,
                                0.0,
                            )
                            .await
                            .ok();
                        rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
                        if rt.flags.rewind_requested.load(Ordering::SeqCst) {
                            *rt.driver.lock().await = Some(handle);
                            break 'outer;
                        }
                        next_prompt = pump_res.last_text.clone();
                        // loop immediately into next turn with interrupt prompt from queue
                        continue 'turn;
                    }
                    PumpOutcome::Settled { status, error } => {
                        state
                            .store
                            .append_event(
                                Some(task_id.clone()),
                                Some(run_id.clone()),
                                "turn_completed",
                                json!({ "status": status, "error": error }),
                            )
                            .await
                            .ok();
                        let summary = if pump_res.last_text.is_empty() {
                            format!("turn {}", status)
                        } else {
                            truncate_chars(&pump_res.last_text, 2000)
                        };
                        state
                            .store
                            .finish_run(
                                &run_id,
                                if error.is_some() {
                                    "failed"
                                } else {
                                    "completed"
                                },
                                Some(if error.is_some() { 1 } else { 0 }),
                                &summary,
                                &base_tree,
                                "",
                                None,
                                pump_res.cost_usd,
                            )
                            .await
                            .ok();
                        if pump_res.tokens > 0 {
                            state.store.append_event(Some(task_id.clone()), Some(run_id.clone()), "turn_usage", json!({ "tokens": pump_res.tokens, "costUsd": pump_res.cost_usd })).await.ok();
                        }
                        if rt.flags.rewind_requested.load(Ordering::SeqCst) {
                            *rt.driver.lock().await = Some(handle);
                            break 'outer;
                        }
                    }
                }

                if task.mode == "session" {
                    state
                        .store
                        .patch_task(
                            &task_id,
                            json!({ "status": "ready", "activeRunId": Value::Null }),
                        )
                        .await
                        .ok();
                    state.hub.publish_push(
                        "overview",
                        json!({ "reason": "session_idle", "taskId": task_id }),
                    );
                    *rt.driver.lock().await = Some(handle);
                    break 'outer;
                }

                // Mark implementation WU done, verification WU running
                state
                    .store
                    .upsert_work_unit(
                        &task_id,
                        &format!("wu_{}_1", short6(&task_id)),
                        "代码实现",
                        "done",
                    )
                    .await
                    .ok();
                state
                    .store
                    .upsert_work_unit(
                        &task_id,
                        &format!("wu_{}_2", short6(&task_id)),
                        "独立验证与交付",
                        "running",
                    )
                    .await
                    .ok();
                state
                    .store
                    .patch_task(&task_id, json!({ "status": "verifying" }))
                    .await
                    .ok();
                state.hub.publish_push(
                    "overview",
                    json!({ "reason": "verifying", "taskId": task_id }),
                );

                // Hypothesis proposed before verification verdict
                let hyp_id = new_id("hyp");
                state
                    .store
                    .upsert_hypothesis(
                        &task_id,
                        &hyp_id,
                        &format!("第 {} 轮实现方案可满足目标并通过独立验收", attempt),
                        "proposed",
                        &truncate_chars(&pump_res.last_text, 600),
                    )
                    .await
                    .ok();

                let cmds = self
                    .store_task(&state.store, &task_id)
                    .await
                    .map(|t| t.verify_commands)
                    .unwrap_or_else(|_| task.verify_commands.clone());
                let verify_profile =
                    self.effective_verify_policy_profile(&task_id, &task.autonomy_profile);

                let mut ver = verify::execute_verification_with_policy(
                    &cmds,
                    std::path::Path::new(&eff_cwd),
                    &prot_snap,
                    verify::VERIFY_TIMEOUT_MS,
                    Some(rt.cancel_signal.clone()),
                    verify_profile,
                )
                .await;
                if rt.flags.rewind_requested.load(Ordering::SeqCst) {
                    state
                        .store
                        .finish_run(
                            &run_id,
                            "cancelled",
                            None,
                            "interrupted for workspace rewind",
                            &base_tree,
                            "",
                            Some("cancelled"),
                            0.0,
                        )
                        .await
                        .ok();
                    *rt.driver.lock().await = Some(handle);
                    break 'outer;
                }
                if rt.flags.cancel_requested.load(Ordering::SeqCst) || ver.status == "cancelled" {
                    handle.close();
                    state
                        .store
                        .finish_run(
                            &run_id,
                            "cancelled",
                            None,
                            "cancelled during verification",
                            &base_tree,
                            "",
                            Some("cancelled"),
                            0.0,
                        )
                        .await
                        .ok();
                    state
                        .store
                        .update_task_status(&task_id, "cancelled", Some("task_cancelled"))
                        .await
                        .ok();
                    self.cancel_task_open_gates(&state, &task_id).await;
                    workspace::release_workspace(&state.store, &ws_ref, &task_id, false).await;
                    *rt.workspace.lock() = None;
                    *rt.driver.lock().await = None;
                    hb_stop.store(true, Ordering::SeqCst);
                    return Ok(());
                }
                let artifact_name = format!("verify-attempt-{}.log", attempt);
                let log_path = verify::write_artifact(
                    &state.store.artifacts_dir(),
                    &task_id,
                    &artifact_name,
                    &ver.full_log,
                );

                if (ver.status == "passed" || ver.status == "none_configured")
                    && task.mode != "session"
                    && let Some(m_spec) = state.store.get_task_mobile_spec(&task_id).await
                {
                    state
                        .store
                        .append_event(
                            Some(task_id.clone()),
                            None,
                            "mobile_verify_started",
                            json!({ "platform": m_spec.platform, "attempt": attempt }),
                        )
                        .await
                        .ok();
                    let tools = crate::mobile::MobileToolBins::from(&state.config);
                    let m_res = crate::mobile::run_mobile_verify(
                        &state.store,
                        &task_id,
                        std::path::Path::new(&eff_cwd),
                        &m_spec,
                        &tools,
                    )
                    .await;
                    if m_res.status == "infra_busy" {
                        state
                            .store
                            .create_gate(
                                Some(task_id.clone()),
                                "device_busy",
                                "移动设备/模拟器正被占用",
                                &m_res.summary,
                                "medium",
                                &json!({ "kind": "device_busy" }),
                                vec![
                                    GateChoice {
                                        id: "retry_pool".into(),
                                        label: "重试验证".into(),
                                    },
                                    GateChoice {
                                        id: "abort".into(),
                                        label: "终止任务".into(),
                                    },
                                ],
                                Some("retry_pool".into()),
                                json!({}),
                                None,
                            )
                            .await
                            .ok();
                        state
                            .store
                            .patch_task(
                                &task_id,
                                json!({ "status": "stagnated", "activeRunId": Value::Null }),
                            )
                            .await
                            .ok();
                        state.hub.publish_push(
                            "overview",
                            json!({ "reason": "device_busy", "taskId": task_id }),
                        );
                        *rt.driver.lock().await = Some(handle);
                        hb_stop.store(true, Ordering::SeqCst);
                        return Ok(());
                    }
                    ver.summary = format!("{}\n\n[移动端验证] {}", ver.summary, m_res.summary);
                    if let Some(obj) = ver.log_digest.as_object_mut() {
                        obj.insert("mobile".into(), crate::mobile::to_value(&m_res));
                        if !m_res.screenshots.is_empty() {
                            obj.insert("mobileScreenshots".into(), json!(m_res.screenshots));
                        }
                    }
                    if m_res.passed {
                        ver.status = "passed".into();
                    } else {
                        ver.status = "failed".into();
                        ver.signature_hash = sha256_hex(
                            format!("mobile:{}:{}", m_res.platform, m_res.summary).as_bytes(),
                        );
                    }
                }

                let ver_rec = VerificationRecord {
                    id: new_id("ver"),
                    task_id: task_id.clone(),
                    run_id: Some(run_id.clone()),
                    attempt,
                    status: ver.status.clone(),
                    commands: if cmds.is_empty() {
                        verify::detect_verify_commands(std::path::Path::new(&eff_cwd))
                    } else {
                        cmds.clone()
                    },
                    tree_hash: ver.tree_hash.clone(),
                    baseline_tree_hash: base_tree.clone(),
                    protected_violations: ver.protected_violations.clone(),
                    log_digest: ver.log_digest.clone(),
                    log_artifact_id: log_path.clone(),
                    created_at: now_ms(),
                };
                state.store.save_verification(&ver_rec).await.ok();
                let run_status = match ver.status.as_str() {
                    "passed" => "passed",
                    "none_configured" => "unverified",
                    _ => "failed",
                };
                state
                    .store
                    .finish_run(
                        &run_id,
                        run_status,
                        Some(if ver.status == "passed" { 0 } else { 1 }),
                        &ver.summary,
                        &ver.tree_hash,
                        &ver.signature_hash,
                        Some(&ver.status),
                        pump_res.cost_usd,
                    )
                    .await
                    .ok();
                if pump_res.tokens > 0 || pump_res.cost_usd > 0.0 {
                    let cur_spent = state
                        .store
                        .get_task(&task_id)
                        .await
                        .ok()
                        .flatten()
                        .map(|t| t.spent_usd)
                        .unwrap_or(0.0);
                    state
                        .store
                        .patch_task(
                            &task_id,
                            json!({ "spentUsd": cur_spent + pump_res.cost_usd }),
                        )
                        .await
                        .ok();
                }

                if ver.status == "none_configured" {
                    state
                        .store
                        .upsert_work_unit(
                            &task_id,
                            &format!("wu_{}_2", short6(&task_id)),
                            "独立验证与交付",
                            "pending",
                        )
                        .await
                        .ok();
                    let _ = state.store.create_gate(Some(task_id.clone()), "verify_required", "缺少独立验收命令，暂不标记完成",
                        &format!("未检测到可运行的验收命令（仓库无 Cargo/Package.swift/go.mod/package.json/verify.sh，且未手动指定 verifyCommands）。Agent 自报完成不可直接采信。\n可在备注中按行填写验收命令后选择「补充命令后重验」，或审阅代码后显式选择「接受未验证交付」。\nAgent 说明：{}", truncate_chars(&pump_res.last_text, 600)),
                        "high", &json!({ "kind": "verify_required", "attempt": attempt }),
                        vec![
                            GateChoice { id: "provide_and_retry".into(), label: "补充命令后重验（备注填写命令）".into() },
                            GateChoice { id: "accept_unverified".into(), label: "接受未验证交付（明确知情确认）".into() },
                            GateChoice { id: "abort".into(), label: "终止任务".into() },
                        ], Some("provide_and_retry".into()), json!({ "attempt": attempt }), Some(format!("verify-required:{}:a{}", task_id, attempt))).await.ok();
                    state.hub.publish_push(
                        "overview",
                        json!({ "reason": "verify_required", "taskId": task_id }),
                    );
                    *rt.driver.lock().await = Some(handle);
                    hb_stop.store(true, Ordering::SeqCst);
                    return Ok(());
                }

                if ver.status == "passed" {
                    state
                        .store
                        .upsert_hypothesis(
                            &task_id,
                            &hyp_id,
                            &format!("第 {} 轮实现方案可满足目标并通过独立验收", attempt),
                            "supported",
                            &ver.summary,
                        )
                        .await
                        .ok();
                    state
                        .store
                        .upsert_work_unit(
                            &task_id,
                            &format!("wu_{}_2", short6(&task_id)),
                            "独立验证与交付",
                            "done",
                        )
                        .await
                        .ok();
                    state.store.patch_task(&task_id, json!({ "status": "done", "activeRunId": Value::Null, "failureSig": "", "repeatFailCount": 0 })).await.ok();
                    state
                        .store
                        .append_task_done(
                            &task_id,
                            Some(run_id.clone()),
                            workstation_protocol::TaskDonePayload::new(ver.summary.clone())
                                .with_tree_hash(ver.tree_hash.clone()),
                        )
                        .await
                        .ok();
                    state.hub.publish_push("overview", json!({ "reason": workstation_protocol::event::TASK_DONE_KIND, "taskId": task_id }));
                    // Release pool / in-place writer leases; keep worktree dir for review.
                    workspace::release_workspace(&state.store, &ws_ref, &task_id, true).await;
                    *rt.workspace.lock() = None;
                    *rt.driver.lock().await = Some(handle);
                    hb_stop.store(true, Ordering::SeqCst);
                    return Ok(());
                }

                // Failed verification -> rejected hypothesis + evidence ledger
                let fail_sig = if !ver.signature_hash.is_empty() {
                    ver.signature_hash.clone()
                } else {
                    sha256_hex(ver.summary.as_bytes())
                };
                if fail_sig == last_failed_sig && !fail_sig.is_empty() {
                    repeat_fail += 1;
                } else {
                    repeat_fail = 1;
                    last_failed_sig = fail_sig.clone();
                }
                state
                    .store
                    .upsert_hypothesis(
                        &task_id,
                        &hyp_id,
                        &format!("第 {} 轮方案可达成目标", attempt),
                        "rejected",
                        &ver.summary,
                    )
                    .await
                    .ok();

                let tree_same = !prev_failed_tree.is_empty() && prev_failed_tree == ver.tree_hash;
                prev_failed_tree = ver.tree_hash.clone();
                state
                    .store
                    .patch_task(
                        &task_id,
                        json!({ "failureSig": fail_sig, "repeatFailCount": repeat_fail }),
                    )
                    .await
                    .ok();
                state
                    .store
                    .add_decision(
                        &task_id,
                        &format!("第 {} 轮验收未过，转向下一轮修复", attempt),
                        &truncate_chars(&ver.summary, 800),
                    )
                    .await
                    .ok();

                if repeat_fail >= 3 || (tree_same && repeat_fail >= 2) {
                    state
                        .store
                        .patch_task(
                            &task_id,
                            json!({ "status": "stagnated", "activeRunId": Value::Null }),
                        )
                        .await
                        .ok();
                    let rej = state
                        .store
                        .list_hypotheses(&task_id)
                        .await
                        .unwrap_or_default();
                    let dead_list: Vec<String> = rej
                        .iter()
                        .filter(|h| h.status == "rejected")
                        .take(5)
                        .map(|h| h.evidence.clone())
                        .collect();
                    state.store.create_gate(Some(task_id.clone()), "stagnation", "自动修复陷入语义停滞", &format!("连续多轮出现相同失败特征（{}），已暂停自动重试以免空耗 token。\n最近证伪原因：{}", repeat_fail, truncate_chars(&ver.summary, 600)), "high",
                        &json!({ "kind": "stagnation", "failureSig": fail_sig, "attempts": attempt, "deadEnds": dead_list }),
                        vec![
                            GateChoice { id: "retry_new_direction".into(), label: "换方向继续自修复".into() },
                            GateChoice { id: "abort".into(), label: "终止任务".into() },
                        ], Some("retry_new_direction".into()), json!({}), None).await.ok();
                    state.hub.publish_push(
                        "overview",
                        json!({ "reason": "stagnation", "taskId": task_id }),
                    );
                    *rt.driver.lock().await = Some(handle);
                    hb_stop.store(true, Ordering::SeqCst);
                    return Ok(());
                }

                repair_evidence = Some(format!(
                    "{}\n\n失败签名: {}\n日志摘要: {}",
                    ver.summary,
                    fail_sig,
                    truncate_chars(
                        ver.log_digest
                            .get("summary")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                        1500
                    )
                ));
                *rt.driver.lock().await = Some(handle);
                // Continue outer to drain steers and run next repair turn:
                break 'turn;
            }
        }

        // Loop paused for human gate (stagnated / budget / pool_exhausted) or session idle:
        // keep workspace & slot binding in rt.workspace so resume continues on the same files.
        hb_stop.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn cancel_task_open_gates(&self, state: &Arc<AppState>, task_id: &str) {
        let open = state
            .store
            .list_gates(Some("open".into()), Some(task_id.to_string()), 200)
            .await
            .unwrap_or_default();
        for g in open {
            if let Ok(Some(cg)) = state.store.cancel_gate_from_driver(&g.id).await {
                self.notify_gate_resolved(cg);
            }
        }
    }

    async fn pump_turn(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        _run_id: &str,
        handle: &mut DriverHandle,
        rt: &Arc<TaskRuntime>,
    ) -> PumpResult {
        let mut out = PumpResult {
            outcome: PumpOutcome::Settled {
                status: "completed".into(),
                error: None,
            },
            last_text: String::new(),
            tokens: 0,
            cost_usd: 0.0,
        };
        let responder = handle.ui_responder();
        let turn_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30 * 60);
        let mut interrupt_sent_at: Option<tokio::time::Instant> = None;

        // Active Gate-blocking dialog runs as a cancellable future so `pump_turn` stays responsive to:
        // omp `method:"cancel"`, stream events, driver exit, user cancel/interrupt and turn timeout.
        type DialogFut<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>>;
        let mut dialog_fut: Option<DialogFut<'_>> = None;
        let mut pending_ui: std::collections::VecDeque<(String, String, Value)> =
            std::collections::VecDeque::new();

        let emit_stream_end = |reason: &str| {
            state.hub.publish_push(
                &format!("task_stream:{}", task_id),
                json!({ "kind": "stream_end", "reason": reason }),
            );
        };

        loop {
            if rt.flags.cancel_requested.load(Ordering::SeqCst) {
                self.cancel_task_open_gates(state, task_id).await;
                emit_stream_end("cancelled");
                out.outcome = PumpOutcome::Cancelled;
                return out;
            }
            if rt.flags.interrupt_requested.load(Ordering::SeqCst) {
                if interrupt_sent_at.is_none() {
                    self.cancel_task_open_gates(state, task_id).await;
                    handle.interrupt().await.ok();
                    interrupt_sent_at = Some(tokio::time::Instant::now());
                } else if interrupt_sent_at
                    .map(|t| t.elapsed().as_secs() > 8)
                    .unwrap_or(false)
                {
                    rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
                    emit_stream_end("interrupted");
                    out.outcome = PumpOutcome::Interrupted;
                    return out;
                }
            }

            let remaining = turn_deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                emit_stream_end("timeout");
                out.outcome = PumpOutcome::DriverDied {
                    reason: "turn timed out after 30 minutes".into(),
                };
                handle.interrupt().await.ok();
                return out;
            }

            if dialog_fut.is_none()
                && let Some((id, method, params)) = pending_ui.pop_front()
            {
                let st_c = state.clone();
                let rt_c = rt.clone();
                let resp_c = responder.clone();
                let tid_c = task_id.to_string();
                dialog_fut = Some(Box::pin(async move {
                    self.handle_ui_request(&st_c, &tid_c, &resp_c, &rt_c, id, &method, params)
                        .await;
                }));
            }

            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_millis(200)) => {}
                _ = async { if let Some(f) = dialog_fut.as_mut() { f.as_mut().await; } }, if dialog_fut.is_some() => {
                    drop(dialog_fut.take());
                }
                maybe_ev = handle.events.recv() => {
                    let Some(ev) = maybe_ev else {
                        drop(dialog_fut.take());
                        emit_stream_end("driver_closed");
                        out.outcome = PumpOutcome::DriverDied { reason: "driver event stream closed".into() };
                        return out;
                    };
                    match ev {
                        AgentEvent::TextDelta(d) => {
                            out.last_text.push_str(&d);
                            if out.last_text.len() > 32 * 1024 { let keep = floor_char_boundary(&out.last_text, out.last_text.len() - 32 * 1024); out.last_text.drain(..keep); }
                            state.hub.publish_push(&format!("task_stream:{}", task_id), json!({ "kind": "text_delta", "text": d }));
                        }
                        AgentEvent::ThoughtDelta(d) => {
                            state.hub.publish_push(&format!("task_stream:{}", task_id), json!({ "kind": "thought_delta", "text": d }));
                        }
                        AgentEvent::AssistantMessage { text, tokens, cost_usd } => {
                            if out.last_text.is_empty() || out.last_text.ends_with(&text) || text.len() > out.last_text.len() / 2 {
                                let pfx = char_prefix_bytes(&text, 80); if pfx.is_empty() || !out.last_text.contains(pfx) { out.last_text.push_str(&text); }
                            }
                            out.tokens += tokens;
                            out.cost_usd += cost_usd;
                            state.store.append_event(Some(task_id.to_string()), None, "agent_message", json!({ "text": truncate_chars(&text, 4000) })).await.ok();
                            emit_stream_end("assistant_message");
                        }
                        AgentEvent::ToolStart { id, name, args } => {
                            let short_args = truncate_json(&args, 800);
                            state.store.append_event(Some(task_id.to_string()), None, "tool_started", json!({ "id": id, "toolName": name, "args": short_args })).await.ok();
                        }
                        AgentEvent::ToolEnd { id, name, is_error, preview } => {
                            state.store.append_event(Some(task_id.to_string()), None, "tool_finished", json!({ "id": id, "toolName": name, "isError": is_error, "preview": preview })).await.ok();
                        }
                        AgentEvent::PlanUpdated { items } => {
                            if let Some(arr) = items.as_array() {
                                for (i, it) in arr.iter().take(20).enumerate() {
                                    let title = it.get("title").or_else(|| it.get("content")).and_then(Value::as_str).unwrap_or("步骤");
                                    let st_raw = it.get("status").and_then(Value::as_str).unwrap_or("pending");
                                    let st = if st_raw.contains("completed") || st_raw == "done" { "done" } else if st_raw.contains("progress") || st_raw == "running" { "running" } else { "pending" };
                                    state.store.upsert_work_unit(task_id, &format!("wu_{}_{}", short6(task_id), i), title, st).await.ok();
                                }
                            }
                            state.hub.publish_push(&format!("task_stream:{}", task_id), json!({ "kind": "plan", "items": items }));
                        }
                        AgentEvent::UiRequest { id, method, params } => {
                            match method.as_str() {
                                // Fast / non-blocking UI notifications & auto-cancelled dialogs are handled inline (never wait on a Gate).
                                "cancel" | "notify" | "setStatus" | "setWidget" | "setTitle" | "set_editor_text" | "open_url" | "form" | "ask" => {
                                    self.handle_ui_request(state, task_id, &responder, rt, id, &method, params).await;
                                }
                                // Gate-blocking dialogs are queued into the async dialog future slot so pump_turn never blocks on them.
                                _ => {
                                    pending_ui.push_back((id, method, params));
                                }
                            }
                        }
                        AgentEvent::TurnSettled { status, error, .. } => {
                            drop(dialog_fut.take());
                            emit_stream_end("turn_settled");
                            out.outcome = PumpOutcome::Settled { status, error };
                            return out;
                        }
                        AgentEvent::Exited { code, stderr_tail } => {
                            drop(dialog_fut.take());
                            emit_stream_end("driver_exited");
                            out.outcome = PumpOutcome::DriverDied { reason: format!("exit code {}, stderr: {}", code, truncate_chars(&stderr_tail, 1000)) };
                            return out;
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_ui_request(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        responder: &UiResponder,
        rt: &Arc<TaskRuntime>,
        id: String,
        method: &str,
        params: Value,
    ) {
        let mut gate_rx = self.gate_tx.subscribe();
        let gate_rx = &mut gate_rx;
        if method == "acp_fs_write" {
            let raw_id = params.get("rawId").cloned().unwrap_or(Value::Null);
            let p = params.get("path").and_then(Value::as_str).unwrap_or("");
            let content = params.get("content").and_then(Value::as_str).unwrap_or("");
            let task_opt = state.store.get_task(task_id).await.ok().flatten();
            let abs_p = if PathBuf::from(p).is_absolute() {
                PathBuf::from(p)
            } else {
                task_opt
                    .as_ref()
                    .map(|t| PathBuf::from(&t.effective_cwd).join(p))
                    .unwrap_or_else(|| PathBuf::from(p))
            };
            if let Some(task) = &task_opt
                && let Ok(resolved) = crate::drivers::resolve_write_path_in_workspace(
                    &task.effective_cwd,
                    &abs_p.to_string_lossy(),
                )
            {
                let base = std::fs::canonicalize(&task.effective_cwd)
                    .unwrap_or_else(|_| PathBuf::from(&task.effective_cwd));
                let rel_s = resolved
                    .strip_prefix(&base)
                    .unwrap_or(&resolved)
                    .to_string_lossy()
                    .replace('\\', "/");
                let is_prot = task.protected_paths.iter().any(|rel| {
                    let r = rel.trim_start_matches("./").replace('\\', "/");
                    rel_s == r || rel_s.ends_with(&format!("/{}", r))
                });
                if !is_prot {
                    if let Some(parent) = resolved.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    match std::fs::write(&resolved, content) {
                        Ok(()) => {
                            responder.reply_acp(raw_id.clone(), json!({}));
                            return;
                        }
                        Err(e) => {
                            responder.reply_acp_error(
                                raw_id.clone(),
                                -32003,
                                &format!("write failed: {}", e),
                            );
                            return;
                        }
                    }
                }
            }
            // Outside workspace / sensitive dir / protected verification file: require explicit human Gate approval.
            let p_abs_str = abs_p.to_string_lossy().into_owned();
            let is_prot_or_out = task_opt
                .as_ref()
                .map(|t| {
                    !crate::drivers::resolve_write_path_in_workspace(&t.effective_cwd, &p_abs_str)
                        .is_ok()
                })
                .unwrap_or(true);
            let summary_txt = if is_prot_or_out {
                format!(
                    "目标位于工作区外或敏感目录：{}\n字节数：{}",
                    p_abs_str,
                    content.len()
                )
            } else {
                format!(
                    "目标属于受保护文件（测试/验收脚本等）：{}\n字节数：{}",
                    p_abs_str,
                    content.len()
                )
            };
            let title_txt = if is_prot_or_out {
                "允许写入工作区外/敏感位置文件？"
            } else {
                "允许修改受保护文件？"
            };
            let (g, _) = match state.store.create_gate(Some(task_id.to_string()), "permission", title_txt, &summary_txt, "high", &json!({ "kind": "file_write", "path": p_abs_str, "bytes": content.len(), "contentDigest": crate::types::action_digest(&json!(content)) }), vec![
                GateChoice { id: "allow_once".into(), label: "批准一次".into() }, GateChoice { id: "reject_once".into(), label: "拒绝".into() },
            ], Some("reject_once".into()), json!({ "path": p_abs_str, "content": content }), None).await {
                Ok(v) => v, Err(e) => { responder.reply_acp_error(raw_id.clone(), -32603, &format!("cannot create approval gate: {}", e.message)); return; }
            };
            state.hub.publish_push(
                "overview",
                json!({ "reason": "gate_opened", "gateId": g.id }),
            );
            match wait_gate_choice(state, &g.id, gate_rx, rt, self.gate_timeout_ms).await {
                Some(res)
                    if matches!(
                        res.choice.as_deref(),
                        Some("allow_once") | Some("allow_session")
                    ) =>
                {
                    match std::fs::write(&abs_p, content) {
                        Ok(()) => responder.reply_acp(raw_id.clone(), json!({})),
                        Err(e) => responder.reply_acp_error(
                            raw_id.clone(),
                            -32003,
                            &format!("write failed: {}", e),
                        ),
                    }
                }
                Some(_) => {
                    responder.reply_acp_error(raw_id.clone(), -32001, "write denied by user")
                }
                None => {
                    responder.reply_acp_error(raw_id.clone(), -32004, "write approval timed out")
                }
            }
            return;
        }

        if method == "acp_permission" {
            let acp = params.get("acp").cloned().unwrap_or(Value::Null);
            let raw_id = params.get("rawId").cloned().unwrap_or(Value::Null);
            let tool = acp.get("toolCall").cloned().unwrap_or(Value::Null);
            let title = tool
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("工具执行请求");
            let command = tool
                .get("rawInput")
                .and_then(|r| r.get("command"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let task_rec = state.store.get_task(task_id).await.ok().flatten();
            let cwd = task_rec
                .as_ref()
                .map(|t| t.effective_cwd.clone())
                .unwrap_or_default();
            let task_prof = task_rec
                .as_ref()
                .map(|t| t.autonomy_profile.clone())
                .unwrap_or_else(|| "A2".into());

            let options: Vec<Value> = acp
                .get("options")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let decide = if command.is_empty() {
                policy::evaluate_shell(title, &cwd, &task_prof)
            } else {
                policy::evaluate_shell(command, &cwd, &task_prof)
            };
            let sig = command_sig(command, title);

            let session_ok = decide.risk_class != "critical"
                && decide.risk_class != "high"
                && sig
                    .as_ref()
                    .is_some_and(|s| rt.allowed_signatures.lock().contains(s));
            if (decide.allowed_without_gate || session_ok)
                && let Some(opt_id) = pick_acp_option(&options, true)
            {
                responder.reply_acp(
                    raw_id.clone(),
                    json!({ "outcome": { "outcome": "selected", "optionId": opt_id } }),
                );
                state.store.append_event(Some(task_id.to_string()), None, "policy_auto_allowed", json!({ "title": title, "policy": if session_ok { "session_allowed_signature" } else { decide.reason.as_str() } })).await.ok();
                return;
            }

            let (g_choices, choice_map) = build_choices_from_acp(&options);
            let rec = g_choices
                .iter()
                .find(|c| {
                    choice_map
                        .get(c.id.as_str())
                        .and_then(|v| v.get("isAllow"))
                        .and_then(Value::as_bool)
                        == Some(true)
                })
                .map(|c| c.id.clone());
            let action = json!({ "kind": "acp_permission", "toolCallId": tool.get("toolCallId"), "command": command, "title": title, "riskClass": decide.risk_class });
            if let Ok((g, _)) = state
                .store
                .create_gate(
                    Some(task_id.to_string()),
                    "permission",
                    title,
                    &format!(
                        "风险等级 {} · {} · digest {}",
                        decide.risk_class,
                        decide.reason,
                        decide
                            .action_digest
                            .get(..14)
                            .unwrap_or(&decide.action_digest)
                    ),
                    &decide.risk_class,
                    &action,
                    g_choices,
                    rec,
                    json!({ "acpOptions": options, "choiceMap": choice_map }),
                    None,
                )
                .await
            {
                state.hub.publish_push(
                    "overview",
                    json!({ "reason": "gate_opened", "gateId": g.id }),
                );
                if let Some(res) =
                    wait_gate_choice(state, &g.id, gate_rx, rt, self.gate_timeout_ms).await
                {
                    let ctx = state.store.get_gate_context(&g.id).await;
                    let choice_id = res.choice.as_deref().unwrap_or("");
                    if let Some(ent) = ctx.get("choiceMap").and_then(|m| m.get(choice_id)) {
                        let is_allow = ent.get("isAllow").and_then(Value::as_bool).unwrap_or(false);
                        let kind_l = ent
                            .get("kind")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_lowercase();
                        if is_allow
                            && decide.risk_class != "high"
                            && decide.risk_class != "critical"
                            && (choice_id == "allow_session"
                                || kind_l.contains("always")
                                || kind_l.contains("session"))
                            && let Some(ref s) = sig
                        {
                            rt.allowed_signatures.lock().insert(s.clone());
                        }
                        if let Some(opt) = ent.get("optionId").and_then(Value::as_str) {
                            responder.reply_acp(
                                raw_id.clone(),
                                json!({ "outcome": { "outcome": "selected", "optionId": opt } }),
                            );
                        } else {
                            responder.reply_acp(
                                raw_id.clone(),
                                json!({ "outcome": { "outcome": "cancelled" } }),
                            );
                        }
                    } else {
                        responder.reply_acp(
                            raw_id.clone(),
                            json!({ "outcome": { "outcome": "cancelled" } }),
                        );
                    }
                    state
                        .store
                        .patch_task(task_id, json!({ "status": "running" }))
                        .await
                        .ok();
                    return;
                }
            }
            responder.reply_acp(
                raw_id.clone(),
                json!({ "outcome": { "outcome": "cancelled" } }),
            );
            return;
        }

        // omp extension_ui_request (aligned with omp RPC v2 ExtensionUiRequest schema)
        // Fire-and-forget notifications in omp never register a pendingRequests entry: never reply or open a Gate for them.
        match method {
            "notify" => {
                state.hub.publish_push(&format!("task_stream:{}", task_id), json!({
                    "kind": "notice", "message": params.get("message").and_then(Value::as_str).unwrap_or(""),
                    "notifyType": params.get("notifyType").cloned().unwrap_or(Value::Null)
                }));
                return;
            }
            "setStatus" => {
                state.hub.publish_push(&format!("task_stream:{}", task_id), json!({
                    "kind": "status", "statusKey": params.get("statusKey").cloned().unwrap_or(Value::Null),
                    "statusText": params.get("statusText").cloned().unwrap_or(Value::Null)
                }));
                return;
            }
            "setWidget" => {
                state.hub.publish_push(&format!("task_stream:{}", task_id), json!({
                    "kind": "widget", "widgetKey": params.get("widgetKey").cloned().unwrap_or(Value::Null),
                    "widgetLines": params.get("widgetLines").cloned().unwrap_or(Value::Null),
                    "widgetPlacement": params.get("widgetPlacement").cloned().unwrap_or(Value::Null)
                }));
                return;
            }
            "setTitle" => {
                if let Some(t) = params
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                {
                    let short_t = truncate_chars(t, 120);
                    state
                        .store
                        .patch_task(task_id, json!({ "title": short_t }))
                        .await
                        .ok();
                    state.hub.publish_push(
                        "overview",
                        json!({ "reason": "title_changed", "taskId": task_id }),
                    );
                }
                return;
            }
            "set_editor_text" => {
                state.hub.publish_push(&format!("task_stream:{}", task_id), json!({
                    "kind": "editor_text", "text": params.get("text").and_then(Value::as_str).unwrap_or("")
                }));
                return;
            }
            "open_url" => {
                let url = params.get("url").and_then(Value::as_str).unwrap_or("");
                state.store.append_event(Some(task_id.to_string()), None, "agent_open_url", json!({
                    "url": truncate_chars(url, 500),
                    "instructions": truncate_chars(params.get("instructions").and_then(Value::as_str).unwrap_or(""), 300)
                })).await.ok();
                state.hub.publish_push(
                    &format!("task_stream:{}", task_id),
                    json!({ "kind": "open_url", "url": url }),
                );
                return;
            }
            "cancel" => {
                // omp timed out or aborted a dialog and removed pendingRequests[targetId]: close our matching Gate and do not reply.
                if let Some(target_id) = params.get("targetId").and_then(Value::as_str) {
                    let open = state
                        .store
                        .list_gates(Some("open".into()), Some(task_id.to_string()), 100)
                        .await
                        .unwrap_or_default();
                    for g in open {
                        let ctx = state.store.get_gate_context(&g.id).await;
                        if ctx.get("uiRequestId").and_then(Value::as_str) == Some(target_id)
                            && let Ok(Some(cancelled)) =
                                state.store.cancel_gate_from_driver(&g.id).await
                        {
                            self.notify_gate_resolved(cancelled);
                            state.hub.publish_push("overview", json!({ "reason": "gate_cancelled", "gateId": g.id, "taskId": task_id }));
                        }
                    }
                }
                return;
            }
            _ => {}
        }

        // HTML form (would require WebView which is forbidden) and opt-in `ask` dialog: reply with schema-valid cancel immediately.
        if method == "form" || method == "ask" {
            state.store.append_event(Some(task_id.to_string()), None, "ui_dialog_auto_cancelled", json!({
                "method": method, "title": params.get("title").and_then(Value::as_str).unwrap_or(""),
                "reason": "dialog kind not renderable without WebView or requires opt-in"
            })).await.ok();
            responder.reply_ui(&id, json!({ "cancelled": true }));
            return;
        }

        let approval_flag = params.get("approval").and_then(Value::as_bool);
        let options: Vec<String> = params
            .get("options")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let title = params
            .get("title")
            .and_then(Value::as_str)
            .or_else(|| params.get("message").and_then(Value::as_str))
            .unwrap_or("确认请求")
            .to_string();
        let summary = params
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| params.get("description").and_then(Value::as_str))
            .unwrap_or("")
            .to_string();
        let command = params.get("command").and_then(Value::as_str).unwrap_or("");
        let timeout_ms = params
            .get("timeout")
            .and_then(Value::as_i64)
            .filter(|t| *t > 0)
            .map(|t| {
                (t as u64)
                    .saturating_sub(250)
                    .max(1_000)
                    .min(self.gate_timeout_ms)
            })
            .unwrap_or(self.gate_timeout_ms);
        let task = state.store.get_task(task_id).await.ok().flatten();
        let cwd = task
            .as_ref()
            .map(|t| t.effective_cwd.clone())
            .unwrap_or_default();
        let prof = task
            .as_ref()
            .map(|t| t.autonomy_profile.clone())
            .unwrap_or_else(|| "A2".into());

        let is_permission = if approval_flag == Some(true) || method == "confirm" {
            true
        } else if approval_flag == Some(false) {
            false
        } else {
            method == "select"
                && (!command.is_empty()
                    || options.iter().any(|o| looks_allow(o) || looks_reject(o)))
        };

        if is_permission {
            let (dec, best_cmd) = worst_policy_decision(command, &title, &summary, &cwd, &prof);
            let sig = command_sig(&best_cmd, &title);
            if dec.risk_class != "critical"
                && dec.risk_class != "high"
                && sig
                    .as_ref()
                    .is_some_and(|s| rt.allowed_signatures.lock().contains(s))
            {
                self.reply_omp_allow(responder, &id, method, &options);
                return;
            }
            if dec.allowed_without_gate {
                self.reply_omp_allow(responder, &id, method, &options);
                state
                    .store
                    .append_event(
                        Some(task_id.to_string()),
                        None,
                        "policy_auto_allowed",
                        json!({ "title": title, "policy": dec.reason }),
                    )
                    .await
                    .ok();
                return;
            }

            let g_choices: Vec<GateChoice> = if method == "confirm" {
                vec![
                    GateChoice {
                        id: "allow_once".into(),
                        label: "确认".to_string(),
                    },
                    GateChoice {
                        id: "reject_once".into(),
                        label: "取消".to_string(),
                    },
                ]
            } else {
                vec![
                    GateChoice {
                        id: "allow_once".into(),
                        label: "批准一次".to_string(),
                    },
                    GateChoice {
                        id: "allow_session".into(),
                        label: "本任务内允许同类低风险操作".to_string(),
                    },
                    GateChoice {
                        id: "reject_once".into(),
                        label: "拒绝".to_string(),
                    },
                ]
            };
            let mut gctx = params.clone();
            if let Some(m) = gctx.as_object_mut() {
                m.insert("uiRequestId".into(), json!(id));
                m.insert("command".into(), json!(best_cmd));
            }
            let action = json!({ "kind": "shell_permission", "command": best_cmd, "title": title, "method": method, "riskClass": dec.risk_class });
            if let Ok((g, _)) = state
                .store
                .create_gate(
                    Some(task_id.to_string()),
                    "permission",
                    &title,
                    &format!(
                        "风险等级 {} · {} · 动作指纹 {}",
                        dec.risk_class,
                        dec.reason,
                        &dec.action_digest[..14.min(dec.action_digest.len())]
                    ),
                    &dec.risk_class,
                    &action,
                    g_choices,
                    Some("allow_once".into()),
                    gctx,
                    None,
                )
                .await
            {
                state.hub.publish_push(
                    "overview",
                    json!({ "reason": "gate_opened", "gateId": g.id }),
                );
                match wait_gate_choice(state, &g.id, gate_rx, rt, timeout_ms).await {
                    Some(res) => {
                        if res.status == "resolved" {
                            if is_allow_choice(res.choice.as_deref().unwrap_or("")) {
                                if res.choice.as_deref() == Some("allow_session")
                                    && dec.risk_class != "high"
                                    && dec.risk_class != "critical"
                                    && let Some(ref s) = sig
                                {
                                    rt.allowed_signatures.lock().insert(s.clone());
                                }
                                self.reply_omp_allow(responder, &id, method, &options);
                            } else {
                                self.reply_omp_reject(responder, &id, method, &options);
                            }
                            state
                                .store
                                .patch_task(task_id, json!({ "status": "running" }))
                                .await
                                .ok();
                        }
                        // status != resolved means omp itself cancelled/expired the dialog: pendingRequests already cleaned, do not reply.
                    }
                    None => {
                        let _ = state.store.cancel_gate_from_driver(&g.id).await;
                        responder.reply_ui(&id, json!({ "cancelled": true, "timedOut": true }));
                    }
                }
                return;
            }
            responder.reply_ui(&id, json!({ "cancelled": true }));
            return;
        }

        if method == "input" || method == "editor" {
            let prefill = params.get("prefill").and_then(Value::as_str).unwrap_or("");
            let is_secret = params
                .get("secret")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let sum = if is_secret {
                format!("敏感输入请求（内容不回显在摘要）: {}", title)
            } else if !prefill.is_empty() {
                format!(
                    "{}\n预填内容：{}\n（备注/输入框填写自定义内容后选「提交输入」，直接选提交则采用预填内容）",
                    title,
                    truncate_chars(prefill, 600)
                )
            } else {
                format!("{}\n（在备注/输入框填写文本并选择「提交输入」）", title)
            };
            let mut gctx = params.clone();
            if let Some(m) = gctx.as_object_mut() {
                m.insert("uiRequestId".into(), json!(id));
                m.insert(
                    "inputHint".into(),
                    json!("在 gate.resolve 的 note 或 inputText 字段传入文本内容"),
                );
            }
            let choices = vec![
                GateChoice {
                    id: "submit".into(),
                    label: "提交输入".into(),
                },
                GateChoice {
                    id: "cancel".into(),
                    label: "取消".into(),
                },
            ];
            if let Ok((g, _)) = state
                .store
                .create_gate(
                    Some(task_id.to_string()),
                    "input_request",
                    &title,
                    &sum,
                    "medium",
                    &json!({ "kind": "input_request", "method": method, "title": title }),
                    choices,
                    Some("submit".into()),
                    gctx,
                    None,
                )
                .await
            {
                state.hub.publish_push(
                    "overview",
                    json!({ "reason": "gate_opened", "gateId": g.id }),
                );
                match wait_gate_choice(state, &g.id, gate_rx, rt, timeout_ms).await {
                    Some(res) if res.status == "resolved" => {
                        let c = res.choice.as_deref().unwrap_or("cancel");
                        if c == "submit" || c == "allow_once" || c == "confirm" {
                            let note = state.store.get_gate_note(&g.id).await.unwrap_or_default();
                            let val = if note.is_empty() {
                                prefill.to_string()
                            } else {
                                note
                            };
                            responder.reply_ui(&id, json!({ "value": val }));
                        } else {
                            responder.reply_ui(&id, json!({ "cancelled": true }));
                        }
                        if !rt.flags.cancel_requested.load(Ordering::SeqCst) {
                            state
                                .store
                                .patch_task(task_id, json!({ "status": "running" }))
                                .await
                                .ok();
                        }
                    }
                    Some(_) => {} // driver cancelled
                    None => {
                        let _ = state.store.cancel_gate_from_driver(&g.id).await;
                        responder.reply_ui(&id, json!({ "cancelled": true, "timedOut": true }));
                    }
                }
                return;
            }
            responder.reply_ui(&id, json!({ "cancelled": true }));
            return;
        }

        // Non-permission `select` with real choices: present the actual option strings and return the chosen string in `value`.
        if method == "select" && !options.is_empty() {
            let usable: Vec<String> = options
                .iter()
                .filter(|o| o.chars().count() <= 200)
                .take(50)
                .cloned()
                .collect();
            if usable.is_empty() {
                responder.reply_ui(&id, json!({ "cancelled": true }));
                return;
            }
            let init_idx = params
                .get("initialIndex")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let rec = usable.get(init_idx).or_else(|| usable.first()).cloned();
            let mut gctx = params.clone();
            if let Some(m) = gctx.as_object_mut() {
                m.insert("uiRequestId".into(), json!(id));
            }
            let choices: Vec<GateChoice> = usable
                .iter()
                .map(|o| GateChoice {
                    id: o.clone(),
                    label: o.clone(),
                })
                .collect();
            if let Ok((g, _)) = state
                .store
                .create_gate(
                    Some(task_id.to_string()),
                    "select_request",
                    &title,
                    &truncate_chars(&summary, 600),
                    "medium",
                    &json!({ "kind": "select_request", "method": method, "title": title }),
                    choices,
                    rec,
                    gctx,
                    None,
                )
                .await
            {
                state.hub.publish_push(
                    "overview",
                    json!({ "reason": "gate_opened", "gateId": g.id }),
                );
                match wait_gate_choice(state, &g.id, gate_rx, rt, timeout_ms).await {
                    Some(res) if res.status == "resolved" => {
                        if let Some(c) = res.choice.filter(|c| usable.iter().any(|u| u == c)) {
                            responder.reply_ui(&id, json!({ "value": c }));
                        } else {
                            responder.reply_ui(&id, json!({ "cancelled": true }));
                        }
                        if !rt.flags.cancel_requested.load(Ordering::SeqCst) {
                            state
                                .store
                                .patch_task(task_id, json!({ "status": "running" }))
                                .await
                                .ok();
                        }
                    }
                    Some(_) => {}
                    None => {
                        let _ = state.store.cancel_gate_from_driver(&g.id).await;
                        responder.reply_ui(&id, json!({ "cancelled": true, "timedOut": true }));
                    }
                }
                return;
            }
        }

        // Fallback: never leave an unknown interactive dialog hanging forever without a protocol-valid reply.
        responder.reply_ui(&id, json!({ "cancelled": true }));
    }

    fn reply_omp_allow(&self, responder: &UiResponder, id: &str, method: &str, options: &[String]) {
        if method == "confirm" {
            responder.reply_ui(id, json!({ "confirmed": true }));
        } else {
            responder.reply_ui(id, json!({ "value": pick_omp_option(options, true) }));
        }
    }

    fn reply_omp_reject(
        &self,
        responder: &UiResponder,
        id: &str,
        method: &str,
        options: &[String],
    ) {
        if method == "confirm" {
            responder.reply_ui(id, json!({ "confirmed": false }));
        } else {
            responder.reply_ui(id, json!({ "value": pick_omp_option(options, false) }));
        }
    }

    pub async fn submit_prompt(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        req: &PromptSubmitRequest,
    ) -> RpcResult<Value> {
        if req.text.trim().is_empty() {
            return Err(RpcError::invalid("prompt text must not be empty"));
        }
        let task_opt = if let Some(tid) = &req.task_id {
            state.store.get_task(tid).await?
        } else if let Some(th) = &req.thread_id {
            state.store.get_task_by_thread(th).await?
        } else {
            None
        };
        let Some(task) = task_opt else {
            return Err(RpcError::not_found("task not found for prompt.submit"));
        };
        let task_id = task.id.clone();
        if task.mode == "workflow" {
            let rows = state.store.list_workflow_nodes(&task_id).await;
            let mut forwarded = 0usize;
            for r in &rows {
                if r.get("status").and_then(Value::as_str) != Some("running") {
                    continue;
                }
                if let Some(cid) = r.get("childTaskId").and_then(Value::as_str) {
                    let sub = PromptSubmitRequest {
                        task_id: Some(cid.to_string()),
                        run_id: None,
                        thread_id: None,
                        text: req.text.clone(),
                        mode: req.mode.clone(),
                    };
                    if Box::pin(self.submit_prompt(state, &sub)).await.is_ok() {
                        forwarded += 1;
                    }
                }
            }
            let loop_running_now = self
                .get_or_create_rt(&task_id)
                .await
                .flags
                .loop_running
                .load(Ordering::SeqCst);
            state.store.append_event(Some(task_id.clone()), None, "workflow_user_prompt", json!({
                "text": truncate_chars(&req.text, 2000), "forwardedCount": forwarded, "loopRunning": loop_running_now,
            })).await.ok();
            if forwarded > 0 {
                return Ok(
                    json!({ "localPromptId": new_id("lp"), "status": "forwarded", "taskId": task_id, "forwardedCount": forwarded }),
                );
            }
            if loop_running_now {
                state
                    .store
                    .enqueue_steer(&task_id, &req.text, "workflow")
                    .await
                    .ok();
                return Ok(
                    json!({ "localPromptId": new_id("lp"), "status": "queued_for_next_node", "taskId": task_id }),
                );
            }
            return Err(RpcError::invalid(
                "工作流当前未在运行且没有正在执行的子任务可接收插话。文本已记录在任务时间线（未丢弃、未触发全量重跑）；请在 DAG 面板使用「重跑」或「添加节点」恢复执行。",
            ));
        }
        let rt = self.get_or_create_rt(&task_id).await;
        let loop_running = rt.flags.loop_running.load(Ordering::SeqCst);
        let in_flight = rt.flags.turn_in_flight.load(Ordering::SeqCst);

        if loop_running || in_flight {
            match req.mode.as_str() {
                "interrupt" => {
                    // Store interrupt instruction with marker so outer turn loop consumes it first after abort settles.
                    let marker_text = format!("__INTERRUPT__{}", req.text);
                    let sid = state
                        .store
                        .enqueue_steer(&task_id, &marker_text, "interrupt")
                        .await?;
                    rt.flags.interrupt_requested.store(true, Ordering::SeqCst);
                    {
                        let guard = rt.driver.lock().await;
                        if let Some(h) = guard.as_ref() {
                            let _ = h.interrupt().await;
                        }
                    }
                    state.store.append_event(Some(task_id.clone()), None, "prompt_queued", json!({ "steerId": sid, "mode": "interrupt", "preview": truncate_chars(&req.text, 120) })).await.ok();
                    return Ok(
                        json!({ "localPromptId": sid, "status": "interrupting", "taskId": task_id }),
                    );
                }
                "steer" => {
                    if in_flight {
                        let hguard = rt.driver.lock().await;
                        if let Some(h) = hguard.as_ref()
                            && let Ok(true) = h.steer(&req.text).await
                        {
                            state.store.append_event(Some(task_id.clone()), None, "prompt_sent", json!({ "steered": true, "preview": truncate_chars(&req.text, 120) })).await.ok();
                            return Ok(
                                json!({ "localPromptId": new_id("lp"), "status": "steered", "taskId": task_id }),
                            );
                        }
                    }
                    let sid = state
                        .store
                        .enqueue_steer(&task_id, &req.text, "steer")
                        .await?;
                    return Ok(
                        json!({ "localPromptId": sid, "status": "queued", "taskId": task_id }),
                    );
                }
                _ => {
                    let sid = state
                        .store
                        .enqueue_steer(&task_id, &req.text, "auto")
                        .await?;
                    return Ok(
                        json!({ "localPromptId": sid, "status": "queued", "taskId": task_id }),
                    );
                }
            }
        }

        // Idle/done/stagnated task: reset failure loop guard and run new turn on existing session
        rt.flags.loop_running.store(false, Ordering::SeqCst);
        state
            .store
            .patch_task(
                &task_id,
                json!({ "status": "ready", "repeatFailCount": 0, "failureSig": "" }),
            )
            .await
            .ok();
        state
            .store
            .append_event(
                Some(task_id.clone()),
                None,
                "prompt_submitted",
                json!({ "text": truncate_chars(&req.text, 500) }),
            )
            .await
            .ok();
        self.spawn_loop(state.clone(), &task_id, Some(req.text.clone()))
            .await?;
        Ok(json!({ "localPromptId": new_id("lp"), "status": "accepted", "taskId": task_id }))
    }

    pub async fn interrupt_turn(&self, _state: &Arc<AppState>, task_id: &str) -> RpcResult<()> {
        let rt = self.get_or_create_rt(task_id).await;
        let g = rt.driver.lock().await;
        if let Some(h) = g.as_ref() {
            h.interrupt().await?;
        }
        drop(g);
        Ok(())
    }

    pub async fn cancel_task(&self, state: &Arc<AppState>, task_id: &str) -> RpcResult<TaskRecord> {
        let rt = self.get_or_create_rt(task_id).await;
        rt.flags.cancel_requested.store(true, Ordering::SeqCst);
        rt.cancel_signal.store(true, Ordering::SeqCst);
        rt.flags.turn_in_flight.store(false, Ordering::SeqCst);
        rt.wf_notify.notify_waiters();
        if let Some(h) = rt.driver.lock().await.take() {
            h.close();
        }
        self.cancel_task_open_gates(state, task_id).await;
        state
            .store
            .update_task_status(task_id, "cancelled", Some("task_cancelled"))
            .await?;
        let ws_opt = {
            let mut g = rt.workspace.lock();
            g.take()
        };
        if let Some(ws) = ws_opt {
            workspace::release_workspace(&state.store, &ws, task_id, false).await;
        }
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_cancelled", "taskId": task_id }),
        );
        state
            .store
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))
    }

    pub async fn rewind_task(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        checkpoint_id: &str,
    ) -> RpcResult<Value> {
        let task = state
            .store
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        let cp = state
            .store
            .get_checkpoint(checkpoint_id)
            .await?
            .ok_or_else(|| RpcError::not_found("checkpoint not found"))?;
        if cp.task_id != task_id {
            return Err(
                RpcError::invalid("checkpoint does not belong to the requested task")
                    .with_reason("checkpoint_task_mismatch"),
            );
        }
        let eff_cwd = std::path::PathBuf::from(&task.effective_cwd);
        if !crate::gitops::is_git_repo(&eff_cwd) {
            return Err(
                RpcError::invalid("workspace is not a git repository").with_reason("not_git_repo")
            );
        }

        let rt = self.get_or_create_rt(task_id).await;
        if rt.flags.turn_in_flight.load(Ordering::SeqCst)
            || rt.flags.loop_running.load(Ordering::SeqCst)
        {
            rt.flags.rewind_requested.store(true, Ordering::SeqCst);
            rt.flags.interrupt_requested.store(true, Ordering::SeqCst);
            rt.cancel_signal.store(true, Ordering::SeqCst);
            rt.wf_notify.notify_waiters();
            {
                let guard = rt.driver.lock().await;
                if let Some(h) = guard.as_ref() {
                    let _ = h.interrupt().await;
                }
            }
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
            while (rt.flags.turn_in_flight.load(Ordering::SeqCst)
                || rt.flags.loop_running.load(Ordering::SeqCst))
                && tokio::time::Instant::now() < deadline
            {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            if rt.flags.turn_in_flight.load(Ordering::SeqCst)
                || rt.flags.loop_running.load(Ordering::SeqCst)
            {
                rt.flags.rewind_requested.store(false, Ordering::SeqCst);
                rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
                rt.cancel_signal.store(false, Ordering::SeqCst);
                return Err(RpcError::conflict(
                    "REWIND_BUSY",
                    "active turn did not stop before rewind timeout",
                ));
            }
        }
        rt.flags.rewind_requested.store(false, Ordering::SeqCst);
        rt.flags.interrupt_requested.store(false, Ordering::SeqCst);
        rt.cancel_signal.store(false, Ordering::SeqCst);

        let removed =
            crate::gitops::restore_checkpoint_snapshot(&eff_cwd, &self.home, task_id, &cp.tree_oid)
                .await?;
        let (restored_tree_hash, _) = verify::tree_hash_of(&eff_cwd);
        let updated_task = state
            .store
            .record_workspace_rewound(task_id, &cp, &restored_tree_hash, &removed)
            .await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "workspace_rewound", "taskId": task_id, "checkpointId": cp.id }),
        );
        Ok(json!({
            "ok": true,
            "taskId": task_id,
            "checkpoint": cp,
            "treeHash": restored_tree_hash,
            "removedFiles": removed,
            "task": updated_task,
        }))
    }

    pub async fn cleanup_task_checkpoints(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        cwd_hint: Option<&str>,
    ) {
        let deleted = state
            .store
            .delete_task_checkpoints(task_id)
            .await
            .unwrap_or_default();
        if let Some(cwd) = cwd_hint {
            let p = std::path::Path::new(cwd);
            for cp in &deleted {
                crate::gitops::delete_checkpoint_ref(p, &cp.ref_name).await;
            }
        }
        crate::gitops::cleanup_checkpoint_dir(&self.home, task_id);
    }

    pub async fn archive_task(&self, state: &Arc<AppState>, task_id: &str) -> RpcResult<Value> {
        let task = state
            .store
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        if self.is_turn_in_flight(task_id).await {
            self.cancel_task(state, task_id).await.ok();
        }
        self.cleanup_task_checkpoints(state, task_id, Some(&task.effective_cwd))
            .await;
        state.store.archive_or_delete_task(task_id, false).await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_archived", "taskId": task_id }),
        );
        Ok(json!({ "ok": true, "taskId": task_id, "status": "archived" }))
    }

    pub async fn delete_task(&self, state: &Arc<AppState>, task_id: &str) -> RpcResult<Value> {
        let task = state
            .store
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        if self.is_turn_in_flight(task_id).await {
            self.cancel_task(state, task_id).await.ok();
        }
        self.cleanup_task_checkpoints(state, task_id, Some(&task.effective_cwd))
            .await;
        state.store.archive_or_delete_task(task_id, true).await?;
        state.hub.publish_push(
            "overview",
            json!({ "reason": "task_deleted", "taskId": task_id }),
        );
        Ok(json!({ "ok": true, "taskId": task_id, "deleted": true }))
    }

    pub async fn handle_gate_resolved_followup(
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
            "stagnation" => {
                if choice == "retry_new_direction" {
                    let rt = self.get_or_create_rt(tid).await;
                    if rt.flags.loop_running.load(Ordering::SeqCst) {
                        return;
                    }
                    let ma = state
                        .store
                        .get_task(tid)
                        .await
                        .ok()
                        .flatten()
                        .map(|t| (t.max_attempts + 10).max(t.attempt + 5))
                        .unwrap_or(20);
                    state
                        .store
                        .patch_task(
                            tid,
                            json!({ "status": "ready", "repeatFailCount": 0, "maxAttempts": ma }),
                        )
                        .await
                        .ok();
                    self.spawn_loop(state.clone(), tid, Some("人工已审阅停滞现场并批准换方向继续。请彻底放弃此前已证伪的实现思路，分析根因后采用不同方案修复，直到通过 Core 独立验收。".into())).await.ok();
                } else if choice == "abort" {
                    self.cancel_task(state, tid).await.ok();
                }
            }
            "budget" => {
                let ctx = state.store.get_gate_context(&gate.id).await;
                if ctx
                    .get("workflowBudget")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    let rt = self.get_or_create_rt(tid).await;
                    rt.wf_notify.notify_waiters();
                    if !rt.flags.loop_running.load(Ordering::SeqCst) {
                        if choice == "abort" {
                            self.cancel_task(state, tid).await.ok();
                        } else {
                            state
                                .store
                                .patch_task(tid, json!({ "status": "ready" }))
                                .await
                                .ok();
                            self.spawn_loop(state.clone(), tid, None).await.ok();
                        }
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
                    state.store.patch_task(tid, json!({ "status": "ready", "maxAttempts": cur + 5, "repeatFailCount": 0 })).await.ok();
                    self.spawn_loop(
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
            "verify_required" => {
                if choice == "accept_unverified" {
                    state.store.patch_task(tid, json!({ "status": "done", "activeRunId": Value::Null, "failureSig": "", "repeatFailCount": 0 })).await.ok();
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
                    state.store.append_task_done(tid, None, workstation_protocol::TaskDonePayload::new("人工在 verify_required 门禁明确确认接受未验证交付（未执行命令级验收）").with_verification_kind("human_accepted_unverified")).await.ok();
                    state.hub.publish_push("overview", json!({ "reason": workstation_protocol::event::TASK_DONE_KIND, "taskId": tid }));
                } else if choice == "provide_and_retry" {
                    let note = state
                        .store
                        .get_gate_note(&gate.id)
                        .await
                        .unwrap_or_default();
                    let cmds: Vec<String> = note
                        .lines()
                        .flat_map(|l| l.split(';'))
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if cmds.is_empty() {
                        state
                            .store
                            .patch_task(tid, json!({ "status": "verifying" }))
                            .await
                            .ok();
                        let _ = state.store.create_gate(Some(tid.clone()), "verify_required", "补充验收命令不能为空",
                            "上一次选择了「补充命令后重验」，但备注中没有可执行的命令。请在备注/输入框中按行写入验收命令（例如：cargo test 或 ./verify.sh）后再次提交。",
                            "high", &json!({ "kind": "verify_required", "retryOf": gate.id }),
                            vec![
                                GateChoice { id: "provide_and_retry".into(), label: "补充命令后重验（备注填写命令）".into() },
                                GateChoice { id: "accept_unverified".into(), label: "接受未验证交付（明确知情确认）".into() },
                                GateChoice { id: "abort".into(), label: "终止任务".into() },
                            ], Some("provide_and_retry".into()), json!({}), None).await.ok();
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
                    for sp in
                        verify::extract_script_protected_paths(&cmds, std::path::Path::new(&cwd))
                    {
                        if !prot.contains(&sp) {
                            prot.push(sp);
                        }
                    }
                    state.store.patch_task(tid, json!({ "status": "ready", "verifyCommands": cmds, "protectedPaths": prot, "activeRunId": Value::Null, "repeatFailCount": 0, "failureSig": "" })).await.ok();
                    let rt = self.get_or_create_rt(tid).await;
                    if !rt.flags.loop_running.load(Ordering::SeqCst) {
                        self.spawn_loop(state.clone(), tid, Some("人工已补充独立验收命令。请核对当前实现是否满足原始目标，确认后由 Core 运行新验收命令独立复验。".into())).await.ok();
                    }
                } else if choice == "abort" {
                    self.cancel_task(state, tid).await.ok();
                }
            }
            "interrupted" => {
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
                                    .patch_task(&cid, json!({ "status": "ready" }))
                                    .await
                                    .ok();
                                self.spawn_loop(state.clone(), &cid, None).await.ok();
                            }
                            state
                                .store
                                .patch_task(tid, json!({ "status": "ready" }))
                                .await
                                .ok();
                            self.spawn_loop(state.clone(), tid, None).await.ok();
                        } else {
                            state
                                .store
                                .patch_task(tid, json!({ "status": "ready", "repeatFailCount": 0 }))
                                .await
                                .ok();
                            self.spawn_loop(state.clone(), tid, None).await.ok();
                        }
                    }
                } else if choice == "abort" {
                    self.cancel_task(state, tid).await.ok();
                }
            }
            "workflow_node_failed" => {
                let rt = self.get_or_create_rt(tid).await;
                rt.wf_notify.notify_waiters();
                if choice == "abort" {
                    state
                        .store
                        .mark_gates_consumed(std::slice::from_ref(&gate.id))
                        .await
                        .ok();
                    rt.flags.cancel_requested.store(true, Ordering::SeqCst);
                    rt.cancel_signal.store(true, Ordering::SeqCst);
                    if !rt.flags.loop_running.load(Ordering::SeqCst) {
                        self.cancel_task(state, tid).await.ok();
                    }
                } else {
                    if cur_status != "failed" {
                        state
                            .store
                            .patch_task(tid, json!({ "status": "running" }))
                            .await
                            .ok();
                    }
                    if !rt.flags.loop_running.load(Ordering::SeqCst) {
                        state
                            .store
                            .patch_task(tid, json!({ "status": "ready" }))
                            .await
                            .ok();
                        self.spawn_loop(state.clone(), tid, None).await.ok();
                    }
                }
            }
            "workflow_approval" => {
                let rt = self.get_or_create_rt(tid).await;
                rt.wf_notify.notify_waiters();
                if !rt.flags.loop_running.load(Ordering::SeqCst)
                    && !matches!(cur_status.as_str(), "done" | "cancelled" | "failed")
                {
                    state
                        .store
                        .patch_task(tid, json!({ "status": "ready" }))
                        .await
                        .ok();
                    self.spawn_loop(state.clone(), tid, None).await.ok();
                }
            }
            "infra_paused" | "pool_exhausted" | "device_busy" => {
                if matches!(choice, "retry_launch" | "retry_pool") {
                    state
                        .store
                        .patch_task(tid, json!({ "status": "ready", "repeatFailCount": 0 }))
                        .await
                        .ok();
                    self.spawn_loop(state.clone(), tid, None).await.ok();
                } else if choice == "abort" {
                    self.cancel_task(state, tid).await.ok();
                }
            }
            _ => {}
        }
    }

    pub async fn switch_driver(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        task_id: &str,
        target_driver_kind: &str,
        driver_command: Option<String>,
        allow_custom_override: bool,
    ) -> RpcResult<Value> {
        if !allow_custom_override {
            if driver_command
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
            {
                return Err(RpcError::forbidden(
                    "custom driverCommand requires local UDS (auth.full)",
                )
                .with_reason("local_only"));
            }
            if !drivers::is_allowlisted_driver_kind(target_driver_kind) {
                return Err(RpcError::forbidden(format!(
                    "custom driverKind '{}' requires local UDS (auth.full)",
                    target_driver_kind
                ))
                .with_reason("local_only"));
            }
        }
        let task = state
            .store
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        let is_acp = target_driver_kind.starts_with("acp");

        let resolved_cmd: Option<String> = if is_acp {
            if allow_custom_override {
                driver_command
                    .clone()
                    .or_else(|| {
                        self.driver_env_extra
                            .lock()
                            .unwrap()
                            .get(&format!("__task_acp:{}", task_id))
                            .cloned()
                    })
                    .or_else(|| {
                        target_driver_kind
                            .strip_prefix("acp:")
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty() && s != "acp" && s != "acp-v1")
                    })
                    .or_else(|| Some("claude-code-acp".into()))
            } else {
                Some("claude-code-acp".into())
            }
        } else if allow_custom_override {
            driver_command
                .clone()
                .or_else(|| {
                    self.driver_env_extra
                        .lock()
                        .unwrap()
                        .get(&format!("__task_driver:{}", task_id))
                        .cloned()
                })
                .or_else(|| self.default_omp_bin.clone())
        } else {
            self.default_omp_bin.clone()
        };

        drivers::validate_driver_binary(
            target_driver_kind,
            resolved_cmd.as_deref(),
            self.default_omp_bin.as_deref(),
            allow_custom_override,
        )?;

        if let Some(c) = &resolved_cmd {
            let exe = first_command_token(c);
            if !executable_available(&exe) {
                return Err(RpcError::new("DRIVER_NOT_FOUND", format!("目标 Harness 可执行程序未找到：'{}'。请先安装该 Harness 或在 driverCommand 中指定正确的可执行命令；本次切换未修改原任务。", exe)).with_reason("driver_executable_not_found"));
            }
        }

        let cap = capsule::build_capsule(&state.store, &task, target_driver_kind).await;
        let rt = self.get_or_create_rt(task_id).await;
        if rt.flags.loop_running.load(Ordering::SeqCst)
            || rt.flags.turn_in_flight.load(Ordering::SeqCst)
        {
            rt.flags.cancel_requested.store(true, Ordering::SeqCst);
            rt.cancel_signal.store(true, Ordering::SeqCst);
            rt.wf_notify.notify_waiters();
            {
                if let Some(h) = rt.driver.lock().await.as_ref() {
                    let _ = h.interrupt().await;
                }
            }
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
            while rt.flags.loop_running.load(Ordering::SeqCst)
                && tokio::time::Instant::now() < deadline
            {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            if rt.flags.loop_running.load(Ordering::SeqCst) {
                return Err(RpcError::conflict(
                    "SWITCH_BUSY",
                    "旧执行循环未能在 10 秒内停止，已放弃切换以避免两个循环并发执行；请稍候重试",
                ));
            }
        }
        if let Some(h) = rt.driver.lock().await.take() {
            h.close();
        }

        state
            .store
            .save_capsule(
                task_id,
                &task.driver_kind,
                target_driver_kind,
                &cap.summary_markdown,
                cap.estimated_tokens,
                cap.omitted_count,
                &cap.capsule,
            )
            .await
            .ok();
        state
            .store
            .add_decision(
                task_id,
                &format!("跨 Harness 切换到 {}", target_driver_kind),
                &format!(
                    "上下文胶囊估算 {} tokens，省略 {} 条历史事件",
                    cap.estimated_tokens, cap.omitted_count
                ),
            )
            .await
            .ok();

        if allow_custom_override {
            self.authorize_local_task(task_id);
            if let Some(cmd) = &driver_command {
                let key = if is_acp {
                    format!("__task_acp:{}", task_id)
                } else {
                    format!("__task_driver:{}", task_id)
                };
                self.driver_env_extra
                    .lock()
                    .unwrap()
                    .insert(key, cmd.clone());
            }
        }

        let new_driver_kind = if is_acp {
            if !allow_custom_override {
                "acp-v1".into()
            } else if target_driver_kind == "acp" || target_driver_kind == "acp-v1" {
                format!(
                    "acp:{}",
                    resolved_cmd
                        .clone()
                        .unwrap_or_else(|| "claude-code-acp".into())
                )
            } else {
                target_driver_kind.to_string()
            }
        } else {
            "omp-rpc".into()
        };
        state
            .store
            .patch_task(
                task_id,
                json!({ "threadId": Value::Null, "status": "ready", "activeRunId": Value::Null }),
            )
            .await
            .ok();
        let dk = new_driver_kind.clone();
        let tid = task_id.to_string();
        state
            .store
            .db
            .run(move |conn| -> anyhow::Result<()> {
                conn.execute(
                    "UPDATE tasks SET driver_kind=? WHERE id=?",
                    rusqlite::params![dk, tid],
                )?;
                Ok(())
            })
            .await
            .map_err(internal_err)?;

        let first_prompt = if task.mode == "workflow" {
            None
        } else {
            Some(format!(
                "你刚通过上下文胶囊接手此任务（跨 Harness 交接）。以下是完整交接上下文，请直接接着推进剩余实现直至通过独立验收：\n\n{}",
                cap.summary_markdown
            ))
        };
        self.spawn_loop(state.clone(), task_id, first_prompt)
            .await
            .ok();
        state.hub.publish_push(
            "overview",
            json!({ "reason": "driver_switched", "taskId": task_id }),
        );
        Ok(
            json!({ "ok": true, "taskId": task_id, "targetDriverKind": target_driver_kind, "driverKind": new_driver_kind, "mode": task.mode, "estimatedTokens": cap.estimated_tokens }),
        )
    }

    pub async fn cancel_running_workflow_nodes(&self, task_id: &str, node_ids: &[String]) {
        if node_ids.is_empty() {
            return;
        }
        let rt = self.get_or_create_rt(task_id).await;
        {
            let map = rt.node_cancels.lock();
            for nid in node_ids {
                if let Some(flag) = map.get(nid) {
                    flag.store(true, Ordering::SeqCst);
                }
            }
        }
        rt.wf_notify.notify_waiters();
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn apply_workflow_mutation(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        task_id: &str,
        expected_graph_version: Option<i64>,
        idempotency_key: Option<String>,
        actor: &str,
        reason: &str,
        ops: Vec<crate::workflow_edit::GraphOp>,
    ) -> RpcResult<Value> {
        self.mutate_workflow_request(
            state,
            workstation_protocol::WorkflowMutateRequest {
                task_id: task_id.to_string(),
                ops,
                expected_graph_version,
                idempotency_key,
                actor: Some(actor.to_string()),
                reason: Some(reason.to_string()),
            },
        )
        .await
    }

    pub async fn mutate_workflow_request(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        req: workstation_protocol::WorkflowMutateRequest,
    ) -> RpcResult<Value> {
        let task_id = req.task_id.clone();
        let actor = workstation_application::ActorContext::from_actor_id(
            req.actor.as_deref().unwrap_or("local-user"),
        );
        let svc = crate::app_runtime::graph_app_service(state);
        let out = svc.mutate(req, &actor).await.map_err(RpcError::from)?;
        let mut res = out.result;
        let cancel_child_task_ids = out.cancel_child_task_ids;
        let should_spawn = out.should_spawn;

        let cancel_node_ids: Vec<String> = res
            .get("cancelRunningNodeIds")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.to_string())
                    .collect()
            })
            .unwrap_or_default();
        self.cancel_running_workflow_nodes(&task_id, &cancel_node_ids)
            .await;
        for cid in &cancel_child_task_ids {
            self.cancel_task(state, cid).await.ok();
        }

        let rt = self.get_or_create_rt(&task_id).await;
        rt.wf_notify.notify_waiters();
        if should_spawn {
            let loop_alive = rt.flags.loop_running.load(Ordering::SeqCst);
            if !loop_alive {
                let t = state
                    .store
                    .get_task(&task_id)
                    .await?
                    .map(|t| t.status)
                    .unwrap_or_default();
                if !matches!(t.as_str(), "running" | "verifying" | "repairing") {
                    state
                        .store
                        .patch_task(&task_id, json!({ "status": "ready" }))
                        .await
                        .ok();
                }
                self.spawn_loop(state.clone(), &task_id, None).await.ok();
            }
        }
        let runtime_rows = state.store.list_workflow_nodes(&task_id).await;
        let child_map = state.store.child_runtime_map(&task_id).await;
        let merged_nodes = res
            .get("spec")
            .cloned()
            .and_then(|sv| serde_json::from_value::<crate::workflow::WorkflowSpec>(sv).ok())
            .map(|sp| {
                crate::workflow::merge_workflow_nodes_with_children(&sp, &runtime_rows, &child_map)
            })
            .unwrap_or(runtime_rows);
        if let Some(obj) = res.as_object_mut() {
            obj.insert("nodes".into(), Value::Array(merged_nodes));
        }
        state.hub.publish_push("overview", json!({ "reason": "workflow_graph_mutated", "taskId": task_id, "graphVersion": res.get("graphVersion") }));
        Ok(res)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn apply_workflow_spec(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        task_id: &str,
        expected_graph_version: Option<i64>,
        idempotency_key: Option<String>,
        actor: &str,
        reason: &str,
        target_spec: crate::workflow::WorkflowSpec,
        layout: Option<Value>,
        opts: crate::workflow_edit::ApplySpecOptions,
        start: bool,
    ) -> RpcResult<Value> {
        self.apply_workflow_request(
            state,
            workstation_protocol::ApplyGraphRequest {
                task_id: task_id.to_string(),
                spec: target_spec,
                expected_graph_version,
                idempotency_key,
                actor: Some(actor.to_string()),
                reason: Some(reason.to_string()),
                layout,
                start,
                reset_done_node_ids: opts.reset_done_ids,
                reset_changed_done: opts.reset_changed_done,
                force_locked: opts.force_locked,
                cancel_node_ids: opts.cancel_node_ids,
                detach_removed: opts.detach_removed,
            },
        )
        .await
    }

    pub async fn apply_workflow_request(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        cmd: workstation_protocol::ApplyGraphRequest,
    ) -> RpcResult<Value> {
        let task_id = cmd.task_id.clone();
        let start = cmd.start;
        let fallback_spec = cmd.spec.clone();
        let actor = workstation_application::ActorContext::from_actor_id(
            cmd.actor.as_deref().unwrap_or("local-user"),
        );
        let svc = crate::app_runtime::graph_app_service(state);
        let out = svc.apply_spec(cmd, &actor).await.map_err(RpcError::from)?;
        let mut res = out.result;
        let cancel_child_task_ids = out.cancel_child_task_ids;
        let should_start_loop = out.should_spawn;

        let cancel_node_ids: Vec<String> = res
            .get("cancelRunningNodeIds")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.to_string())
                    .collect()
            })
            .unwrap_or_default();
        self.cancel_running_workflow_nodes(&task_id, &cancel_node_ids)
            .await;
        for cid in &cancel_child_task_ids {
            self.cancel_task(state, cid).await.ok();
        }

        let rt = self.get_or_create_rt(&task_id).await;
        rt.wf_notify.notify_waiters();

        let task_now = state
            .store
            .get_task(&task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))?;
        let detected =
            crate::verify::detect_verify_commands(std::path::Path::new(&task_now.effective_cwd));
        let preflight_spec = res
            .get("spec")
            .cloned()
            .and_then(|v| serde_json::from_value::<crate::workflow::WorkflowSpec>(v).ok())
            .unwrap_or(fallback_spec);
        let preflight = crate::workflow_validate::validate_workflow_spec(
            &preflight_spec,
            &crate::workflow_validate::ValidateContext {
                mode: "instance".into(),
                base_cwd: Some(task_now.effective_cwd.clone()),
                verify_commands: task_now.verify_commands.clone(),
                detected_commands: detected,
                has_parent_mobile: task_now.mode == "workflow"
                    && state.store.get_task_mobile_spec(&task_id).await.is_some(),
            },
        );

        if start && !rt.flags.loop_running.load(Ordering::SeqCst) {
            let has_pending = state
                .store
                .list_workflow_nodes(&task_id)
                .await
                .iter()
                .any(|r| r.get("status").and_then(Value::as_str) == Some("pending"));
            if should_start_loop || has_pending {
                if !matches!(
                    task_now.status.as_str(),
                    "running" | "verifying" | "repairing"
                ) {
                    state
                        .store
                        .patch_task(&task_id, json!({ "status": "ready" }))
                        .await
                        .ok();
                }
                self.spawn_loop(state.clone(), &task_id, None).await.ok();
            }
        }

        let runtime_rows = state.store.list_workflow_nodes(&task_id).await;
        let child_map = state.store.child_runtime_map(&task_id).await;
        let merged_nodes = res
            .get("spec")
            .cloned()
            .and_then(|sv| serde_json::from_value::<crate::workflow::WorkflowSpec>(sv).ok())
            .map(|sp| {
                crate::workflow::merge_workflow_nodes_with_children(&sp, &runtime_rows, &child_map)
            })
            .unwrap_or(runtime_rows);
        if let Some(obj) = res.as_object_mut() {
            obj.insert("nodes".into(), Value::Array(merged_nodes));
            obj.insert(
                "preflight".into(),
                serde_json::to_value(&preflight).unwrap_or(Value::Null),
            );
        }
        state.hub.publish_push("overview", json!({ "reason": "workflow_graph_mutated", "taskId": task_id, "graphVersion": res.get("graphVersion") }));
        Ok(res)
    }

    async fn store_task(&self, store: &Store, task_id: &str) -> RpcResult<TaskRecord> {
        store
            .get_task(task_id)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"))
    }
}

struct PumpResult {
    outcome: PumpOutcome,
    last_text: String,
    tokens: i64,
    cost_usd: f64,
}

enum PumpOutcome {
    Settled {
        status: String,
        error: Option<String>,
    },
    DriverDied {
        reason: String,
    },
    Cancelled,
    Interrupted,
}

async fn wait_gate_choice(
    state: &Arc<AppState>,
    gate_id: &str,
    rx: &mut broadcast::Receiver<GateRecord>,
    rt: &Arc<TaskRuntime>,
    timeout_ms: u64,
) -> Option<GateRecord> {
    if let Ok(Some(g)) = state.store.get_gate(gate_id).await
        && g.status != "open"
    {
        return Some(g);
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    loop {
        let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remain.is_zero() {
            return None;
        }
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {
                if rt.flags.cancel_requested.load(Ordering::SeqCst) { return None; }
                if let Ok(Some(g)) = state.store.get_gate(gate_id).await
                    && g.status != "open" { return Some(g); }
            }
            msg = rx.recv() => {
                match msg {
                    Ok(g) if g.id == gate_id => return Some(g),
                    Ok(_) => continue,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        if let Ok(Some(g)) = state.store.get_gate(gate_id).await
                            && g.status != "open" { return Some(g); }
                    }
                    Err(_) => return None,
                }
            }
        }
    }
}

fn first_command_token(cmd: &str) -> String {
    let t = cmd.trim();
    if let Some(rest) = t.strip_prefix('"')
        && let Some(end) = rest.find('"')
    {
        return rest[..end].to_string();
    }
    if let Some(rest) = t.strip_prefix('\'')
        && let Some(end) = rest.find('\'')
    {
        return rest[..end].to_string();
    }
    t.split_whitespace().next().unwrap_or(t).to_string()
}

fn executable_available(exe: &str) -> bool {
    if exe.trim().is_empty() {
        return false;
    }
    let p = std::path::Path::new(exe);
    if exe.contains('/') {
        return p.is_file();
    }
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in path_env.split(':').filter(|s| !s.is_empty()) {
            if std::path::Path::new(dir).join(exe).is_file() {
                return true;
            }
        }
    }
    false
}

fn is_allow_choice(c: &str) -> bool {
    matches!(
        c.to_lowercase().as_str(),
        "allow_once" | "allow_session" | "allow_always"
    )
}

fn risk_severity(r: &str) -> u8 {
    match r {
        "critical" => 4,
        "high" => 3,
        "medium" => 2,
        _ => 1,
    }
}

fn extract_command_candidates(explicit_cmd: &str, title: &str, summary: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        let t = s.trim();
        if !t.is_empty() && !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
    };
    if !explicit_cmd.trim().is_empty() {
        push(explicit_cmd);
    }
    push(title);
    if !summary.trim().is_empty() {
        push(summary);
    }
    for src in [title, summary] {
        if let Some(pos) = src.find(": ") {
            let tail = src[pos + 2..].trim();
            if !tail.is_empty() {
                push(tail);
            }
        }
        // Extract backtick-quoted command snippets (common in approval titles)
        let mut rest = src;
        while let Some(a) = rest.find('`') {
            let after = &rest[a + 1..];
            if let Some(b) = after.find('`') {
                push(&after[..b]);
                rest = &after[b + 1..];
            } else {
                break;
            }
        }
    }
    if out.is_empty() {
        out.push(title.to_string());
    }
    out
}

fn worst_policy_decision(
    explicit_cmd: &str,
    title: &str,
    summary: &str,
    cwd: &str,
    prof: &str,
) -> (policy::PolicyDecision, String) {
    let cands = extract_command_candidates(explicit_cmd, title, summary);
    let mut best: Option<(policy::PolicyDecision, String, (u8, u8))> = None;
    for c in cands {
        let d = policy::evaluate_shell(&c, cwd, prof);
        let score = (
            risk_severity(&d.risk_class),
            if !d.allowed_without_gate { 1u8 } else { 0u8 },
        );
        if best.as_ref().map(|(_, _, s)| score > *s).unwrap_or(true) {
            best = Some((d, c, score));
        }
    }
    let (d, c, _) = best.unwrap();
    (d, c)
}

fn looks_allow(o: &str) -> bool {
    let l = o.to_lowercase();
    (l.contains("allow")
        || l.contains("approve")
        || l.contains("yes")
        || l.contains("允许")
        || l.contains("批准")
        || l == "y")
        && !looks_reject(o)
}

fn looks_reject(o: &str) -> bool {
    let l = o.to_lowercase();
    l.contains("reject")
        || l.contains("deny")
        || l == "no"
        || l.starts_with("no ")
        || l.contains("cancel")
        || l.contains("abort")
        || l.contains("拒绝")
        || l.contains("取消")
        || l.contains("never")
        || l.contains("不允许")
        || l.contains("不要")
}

fn pick_omp_option(options: &[String], allow: bool) -> String {
    if allow {
        if let Some(o) = options.iter().find(|o| {
            looks_allow(o)
                && !o.to_lowercase().contains("always")
                && !o.to_lowercase().contains("session")
        }) {
            return o.clone();
        }
        if let Some(o) = options.iter().find(|o| looks_allow(o)) {
            return o.clone();
        }
        options.first().cloned().unwrap_or_else(|| "yes".into())
    } else {
        if let Some(o) = options.iter().find(|o| looks_reject(o)) {
            return o.clone();
        }
        options.last().cloned().unwrap_or_else(|| "no".into())
    }
}

fn pick_acp_option(options: &[Value], allow: bool) -> Option<String> {
    let mut fallback = None;
    for o in options {
        let oid = o.get("optionId").and_then(Value::as_str)?;
        let kind = o
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let name = o.get("name").and_then(Value::as_str).unwrap_or("");
        let good = if allow {
            kind.contains("allow") || kind.contains("proceed") || looks_allow(name)
        } else {
            kind.contains("reject") || kind.contains("cancel") || looks_reject(name)
        };
        if good {
            if allow && kind.contains("always") {
                if fallback.is_none() {
                    fallback = Some(oid.to_string());
                }
                continue;
            }
            return Some(oid.to_string());
        }
    }
    fallback
}

fn build_choices_from_acp(options: &[Value]) -> (Vec<GateChoice>, Value) {
    if options.is_empty() {
        return (
            vec![
                GateChoice {
                    id: "allow_once".into(),
                    label: "批准".into(),
                },
                GateChoice {
                    id: "reject_once".into(),
                    label: "拒绝".into(),
                },
            ],
            json!({
                "allow_once": { "optionId": Value::Null, "kind": "allow_once", "isAllow": true },
                "reject_once": { "optionId": Value::Null, "kind": "reject_once", "isAllow": false },
            }),
        );
    }
    let mut out: Vec<GateChoice> = Vec::new();
    let mut map = serde_json::Map::new();
    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (i, o) in options.iter().enumerate() {
        let label = o
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("选项")
            .to_string();
        let kind = o
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let is_allow = if kind.contains("reject") || kind.contains("cancel") || looks_reject(&label)
        {
            false
        } else if kind.contains("allow") || kind.contains("proceed") || looks_allow(&label) {
            true
        } else {
            // Unknown option kind/label: never silently treated as allow; map to explicit optionId but require explicit click
            false
        };
        let base = if !is_allow {
            if kind.contains("reject") || kind.contains("cancel") || looks_reject(&label) {
                "reject_once".to_string()
            } else {
                format!("opt_{}", i)
            }
        } else if kind.contains("always") || kind.contains("session") {
            "allow_session".to_string()
        } else {
            "allow_once".to_string()
        };
        let mut id = base.clone();
        if used.contains(&id) {
            id = format!("{}_{}", base, i);
        }
        used.insert(id.clone());
        let oid = o.get("optionId").cloned().unwrap_or(Value::Null);
        map.insert(
            id.clone(),
            json!({ "optionId": oid, "kind": kind, "isAllow": is_allow }),
        );
        out.push(GateChoice { id, label });
    }
    (out, Value::Object(map))
}

fn contains_shell_control_or_subshell(cmd: &str) -> bool {
    if cmd.contains('\n') || cmd.contains('\r') {
        return true;
    }
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            }
            continue;
        }
        if in_double {
            if c == '\\' {
                let _ = chars.next();
                continue;
            }
            if c == '"' {
                in_double = false;
            } else if c == '`' || (c == '$' && chars.peek() == Some(&'(')) {
                return true;
            }
            continue;
        }
        match c {
            '\'' => in_single = true,
            '"' => in_double = true,
            '\\' => {
                let _ = chars.next();
            }
            ';' | '|' | '&' | '(' | ')' | '{' | '}' | '<' | '>' | '`' => return true,
            '$' if chars.peek() == Some(&'(') => return true,
            _ => {}
        }
    }
    in_single || in_double
}

fn command_sig(cmd: &str, title: &str) -> Option<String> {
    let trimmed_cmd = cmd.trim();
    if trimmed_cmd.is_empty() {
        let trimmed_title = title.trim();
        if trimmed_title.is_empty() {
            return None;
        }
        return Some(format!("title:{}", sha256_hex(trimmed_title.as_bytes())));
    }
    if contains_shell_control_or_subshell(trimmed_cmd) {
        return None;
    }
    let analysis = workstation_cmd_guard::analyze(trimmed_cmd);
    if !analysis.parse_ok
        || analysis.invocations.len() != 1
        || !analysis.redirect_targets.is_empty()
        || analysis
            .control_operators
            .as_ref()
            .is_some_and(|ops| !ops.is_empty())
        || analysis.risk_signals.iter().any(|s| {
            matches!(
                s.as_str(),
                "compound_command"
                    | "background_job"
                    | "pipe_to_shell"
                    | "command_substitution"
                    | "process_substitution"
                    | "variable_expansion"
                    | "write_redirect"
                    | "eval_usage"
                    | "shell_dash_c"
                    | "nested_shell_script"
                    | "dynamic_program_name"
                    | "complexity_limit_exceeded"
                    | "env_assignment_prefix"
            )
        })
    {
        return None;
    }
    let inv = &analysis.invocations[0];
    if inv.argv.is_empty() {
        return None;
    }
    let canonical = serde_json::to_vec(&inv.argv).ok()?;
    Some(format!("cmd:{}", sha256_hex(&canonical)))
}

fn build_repair_prompt(goal: &str, evidence: &str) -> String {
    let evidence_short = truncate_chars(evidence, 4200);
    format!(
        "Core 独立验收未通过（你的自报不能替代独立验证结果）。请根据以下证据修复根因并重新验证。\n原始目标：{}\n\n独立验收证据：\n{}\n\n注意：遵守所有保护路径约束，禁止通过篡改/删除测试断言或降低验收脚本来通过测试。完成后简要说明根因与修复点。",
        truncate_chars(goal, 1500),
        evidence_short
    )
}

fn truncate_json(v: &Value, max_chars: usize) -> Value {
    let s = serde_json::to_string(v).unwrap_or_default();
    if s.len() <= max_chars {
        return v.clone();
    }
    Value::String(truncate_chars(&s, max_chars))
}

fn short6(s: &str) -> String {
    let v: Vec<char> = s.chars().rev().take(6).collect();
    v.into_iter().rev().collect()
}

fn internal_err<E: std::fmt::Display>(e: E) -> RpcError {
    RpcError::internal(e)
}

fn tracing_eprintln(msg: &str) {
    eprintln!("[workstation-supervisor] {}", msg);
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn char_prefix_bytes(s: &str, max_bytes: usize) -> &str {
    &s[..floor_char_boundary(s, max_bytes.min(s.len()))]
}

#[cfg(test)]
mod utf8_boundary_tests {
    use super::{char_prefix_bytes, floor_char_boundary};

    #[test]
    fn multibyte_chinese_prefix_and_drain_never_panic() {
        let text = "已完成首轮实现：独立验证未通过，开始自修复";
        let p = char_prefix_bytes(text, 80);
        assert!(text.starts_with(p));
        assert!(p.len() <= 80);
        let mut buf = text.to_string();
        while buf.len() <= 32 * 1024 {
            buf.push_str(text);
        }
        let keep = floor_char_boundary(&buf, buf.len() - 32 * 1024);
        buf.drain(..keep);
        assert!(buf.len() >= 32 * 1024 && buf.len() <= 32 * 1024 + 4);
        assert!(std::str::from_utf8(buf.as_bytes()).is_ok());
    }
}

#[cfg(test)]
mod command_sig_tests {
    use super::command_sig;

    #[test]
    fn single_simple_command_normalizes_whitespace_and_distinguishes_args() {
        let s1 = command_sig("rm temp.log", "Allow").expect("simple rm should be cacheable");
        let s2 = command_sig("  rm   temp.log  ", "Allow").expect("extra whitespace normalizes");
        let s3 = command_sig("rm other.log", "Allow").expect("different arg should be cacheable");
        let s4 = command_sig("rm temp.log extra.log", "Allow")
            .expect("extra arg should produce distinct signature");
        assert_eq!(s1, s2);
        assert_ne!(s1, s3);
        assert_ne!(s1, s4);
    }

    #[test]
    fn rejects_chaining_pipes_redirects_subshells_substitutions_and_bad_syntax() {
        for cmd in [
            "rm temp.log && echo WB_AUDIT_MARKER",
            "rm temp.log || echo fallback",
            "rm temp.log; echo done",
            "rm temp.log | cat",
            "rm temp.log &",
            "(rm temp.log)",
            "{ rm temp.log; }",
            "rm temp.log > out.txt",
            "rm $(echo temp.log)",
            "rm `echo temp.log`",
            "rm \"$(id)\"",
            "rm $TARGET",
            "FOO=1 rm temp.log",
            "rm temp.log\necho pwn",
            "rm 'unterminated",
        ] {
            assert_eq!(
                command_sig(cmd, "Allow"),
                None,
                "compound/unsafe command '{cmd}' must not be session-cacheable"
            );
        }
    }

    #[test]
    fn empty_command_hashes_full_title_not_two_tokens() {
        let t1 = command_sig("", "run tool alpha").expect("non-empty title fallback");
        let t2 = command_sig("", "run tool beta").expect("non-empty title fallback");
        let t3 = command_sig("   ", "  run tool alpha  ").expect("trimmed title matches");
        assert_eq!(t1, t3);
        assert_ne!(t1, t2);
        assert_eq!(command_sig("", "   "), None);
    }
}
