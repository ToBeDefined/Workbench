//! Performance benchmark and regression tests for event-driven workflow wakeups,
//! tick query consolidation, event-driven cancellation, and hold-excluded child timeouts.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use workstation_server::ServerConfig;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::{ServerHandle, start_server};
use workstation_server::types::*;
use workstation_server::workflow::ActiveTimeoutClock;

/// Serializes async workflow tests in this binary that observe or reset the
/// process-global `workstation_server::workflow::wakeup_stats()` counters or
/// assert tight inter-stage handoff latencies under `--test-threads=4` / llvm-cov.
fn event_driven_test_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// Mock OMP driver that supports:
/// - default: completes immediately
/// - "SLEEP <secs>" in prompt: sleeps for <secs> (interruptible via abort) before completing
const MOCK_OMP_PY: &str = r##"#!/usr/bin/env python3
import sys, json, os, time, threading

def send(o):
    sys.stdout.write(json.dumps(o, ensure_ascii=False) + "\n")
    sys.stdout.flush()

send({"type": "ready"})
abort_ev = threading.Event()
awaiting_pid = None

def run_prompt(pid, msg):
    global awaiting_pid
    sleep_sec = 0.0
    for line in msg.splitlines():
        ls = line.strip()
        if ls.startswith("SLEEP "):
            try:
                sleep_sec = float(ls[6:].strip())
            except Exception:
                pass
    send({"type": "agent_start"})
    if sleep_sec > 0:
        if abort_ev.wait(timeout=sleep_sec):
            send({"type": "prompt_result", "id": pid, "status": "aborted", "sessionSettled": True})
            awaiting_pid = None
            return
    send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "done"}]}})
    send({"type": "prompt_result", "id": pid, "agentInvoked": True, "status": "completed", "sessionSettled": True})
    awaiting_pid = None

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    try:
        m = json.loads(raw)
    except Exception:
        continue
    t = m.get("type"); mid = m.get("id")
    if t == "negotiate_protocol":
        send({"type": "response", "id": mid, "command": t, "success": True, "data": {"protocolVersion": 2}})
    elif t == "get_state":
        send({"type": "response", "id": mid, "command": t, "success": True, "data": {"isSettled": True, "isStreaming": False, "hasPendingAsyncWork": False, "queuedMessageCount": 0}})
    elif t == "abort":
        abort_ev.set()
        send({"type": "response", "id": mid, "command": t, "success": True})
    elif t == "prompt":
        abort_ev.clear()
        awaiting_pid = mid
        send({"type": "response", "id": mid, "command": "prompt", "success": True, "data": {"agentInvoked": True}})
        th = threading.Thread(target=run_prompt, args=(mid, str(m.get("message", ""))), daemon=True)
        th.start()
"##;

fn write_exec(path: &Path, content: &str) {
    std::fs::write(path, content).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    sock: PathBuf,
    dir: PathBuf,
    handle: Option<ServerHandle>,
    rpc: Arc<RpcPipe>,
}

impl Env {
    async fn start() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let dir = tmp.path().join("work");
        std::fs::create_dir_all(&dir).unwrap();
        let sock = PathBuf::from(format!("/tmp/wss-ev-{}.sock", &new_id("e")[..12]));
        let _ = std::fs::remove_file(&sock);
        let omp_script = tmp.path().join("mock_omp.py");
        write_exec(&omp_script, MOCK_OMP_PY);
        let handle = start_server(ServerConfig {
            home,
            socket_path: sock.clone(),
            omp_bin: Some(omp_script.to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await
        .expect("start workstation-server");
        let rpc = Arc::new(RpcPipe::connect(&sock).await.unwrap());
        Self {
            _tmp: tmp,
            sock,
            dir,
            handle: Some(handle),
            rpc,
        }
    }

    fn state(&self) -> Arc<workstation_server::AppState> {
        self.handle.as_ref().unwrap().state.clone()
    }

    async fn req(&self, method: &str, params: Value) -> Value {
        self.rpc
            .request(method, params, 20_000)
            .await
            .unwrap_or_else(|e| panic!("RPC {} failed: {} {}", method, e.code, e.message))
    }

    async fn wait_task_done(&self, tid: &str, timeout_secs: u64) {
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        loop {
            if let Ok(Some(t)) = self.state().store.repos.tasks.get_task(tid).await {
                if t.status == "done" {
                    return;
                }
                if matches!(t.status.as_str(), "failed" | "cancelled") {
                    panic!("task {} ended unexpectedly with status {}", tid, t.status);
                }
            }
            if Instant::now() > deadline {
                panic!("timed out waiting for task {} to finish", tid);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.sock);
    }
}

#[tokio::test]
async fn bench_5_stage_transition_latency_and_idle_8_node_qps() {
    let _serial = event_driven_test_lock().lock().await;
    let mut env = Env::start().await;

    // 1) Measure 5-stage linear mock-agent workflow inter-stage transition latency.
    // We subscribe to hub push notifications to capture exact monotonic timestamps for:
    // - child task `task_done` (emitted as soon as child i finishes in Supervisor::run_loop)
    // - parent `workflow_child_started` for stage i+1 (emitted as soon as execute_node_inner
    //   wakes via status_tx, sends NodeOutcome, run_workflow_loop wakes via out_rx.recv(),
    //   and schedules stage i+1).
    // Before our fix, this handoff waited up to 400ms (child poll) + 500ms (orchestrator sleep) = 900ms.
    let stages = 5usize;
    let mut nodes = Vec::new();
    for i in 0..stages {
        let id = format!("s{}", i + 1);
        let deps: Vec<String> = if i == 0 {
            vec![]
        } else {
            vec![format!("s{}", i)]
        };
        nodes.push(json!({
            "id": id,
            "title": format!("Stage {}", i + 1),
            "kind": "agent",
            "goal": format!("Complete stage {}", i + 1),
            "isolationMode": "in-place",
            "verifyCommands": ["true"],
            "dependsOn": deps,
            "timeoutSec": 30
        }));
    }
    let wf_spec = json!({
        "name": "5-stage-agent-bench",
        "maxParallel": 1,
        "nodes": nodes
    });

    let mut push_rx = env.state().hub.push_tx.subscribe();
    let child_done_times = Arc::new(parking_lot::Mutex::new(std::collections::HashMap::<
        String,
        Instant,
    >::new()));
    let node_child_ids = Arc::new(parking_lot::Mutex::new(std::collections::HashMap::<
        String,
        String,
    >::new()));
    let node_started_times = Arc::new(parking_lot::Mutex::new(std::collections::HashMap::<
        String,
        Instant,
    >::new()));
    let cdt = child_done_times.clone();
    let nci = node_child_ids.clone();
    let nst = node_started_times.clone();
    let collector = tokio::spawn(async move {
        while let Ok(msg) = push_rx.recv().await {
            let (topic, payload) = msg.as_ref();
            let now = Instant::now();
            if topic == "overview" {
                let reason = payload.get("reason").and_then(Value::as_str).unwrap_or("");
                if reason == "workflow_child_started" {
                    if let (Some(nid), Some(cid)) = (
                        payload.get("nodeId").and_then(Value::as_str),
                        payload.get("childTaskId").and_then(Value::as_str),
                    ) {
                        nci.lock().insert(nid.to_string(), cid.to_string());
                        nst.lock().insert(nid.to_string(), now);
                    }
                } else if reason == "task_done"
                    && let Some(tid) = payload.get("taskId").and_then(Value::as_str)
                {
                    cdt.lock().entry(tid.to_string()).or_insert(now);
                }
            }
        }
    });

    let t0 = Instant::now();
    let res = env
        .req(
            "workstation.launch",
            json!({
                "goal": "5 stage agent latency benchmark",
                "mode": "workflow",
                "cwd": env.dir.to_string_lossy(),
                "autonomyProfile": "A3",
                "workflowSpec": wf_spec,
                "autoStart": true
            }),
        )
        .await;
    let tid = res["taskId"]
        .as_str()
        .or_else(|| res["task"]["id"].as_str())
        .unwrap()
        .to_string();
    env.wait_task_done(&tid, 30).await;
    let total_5_stage_ms = t0.elapsed().as_secs_f64() * 1000.0;
    collector.abort();

    let nci_map = node_child_ids.lock().clone();
    let nst_map = node_started_times.lock().clone();
    let cdt_map = child_done_times.lock().clone();
    let mut handoff_ms = Vec::new();
    for i in 1..stages {
        let prev_nid = format!("s{}", i);
        let next_nid = format!("s{}", i + 1);
        let prev_cid = nci_map
            .get(&prev_nid)
            .unwrap_or_else(|| panic!("missing childTaskId for {}", prev_nid));
        let prev_done = cdt_map
            .get(prev_cid)
            .unwrap_or_else(|| panic!("missing task_done timestamp for child {}", prev_cid));
        let next_start = nst_map
            .get(&next_nid)
            .unwrap_or_else(|| panic!("missing workflow_child_started timestamp for {}", next_nid));
        handoff_ms.push(
            next_start
                .saturating_duration_since(*prev_done)
                .as_secs_f64()
                * 1000.0,
        );
    }
    handoff_ms.sort_by(|a, b| a.total_cmp(b));
    let median_handoff = handoff_ms[handoff_ms.len() / 2];
    let p95_handoff = handoff_ms[((handoff_ms.len() as f64 * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(handoff_ms.len() - 1)];
    eprintln!(
        "[BENCH] 5-stage mock-agent workflow: total={:.1}ms, handoff_ms={:?}, median={:.2}ms, p95={:.2}ms",
        total_5_stage_ms, handoff_ms, median_handoff, p95_handoff
    );
    // Acceptance criterion: median inter-stage transition overhead < 25ms and p95 (max of 4
    // handoffs) < 100ms (down from 400-900ms polling baseline), allowing shared CI runner and
    // LLVM coverage instrumentation scheduling jitter on the tail sample.
    assert!(
        median_handoff < 25.0,
        "expected median inter-stage transition overhead < 25ms, got {:.2}ms (handoff_ms={:?})",
        median_handoff,
        handoff_ms
    );
    assert!(
        p95_handoff < 100.0,
        "expected p95 inter-stage transition overhead < 100ms, got {:.2}ms (handoff_ms={:?})",
        p95_handoff,
        handoff_ms
    );

    // 2) Measure 5-second steady-state idle SQLite read QPS and wakeups with 8 parallel mock-agent nodes
    let mut parallel_nodes = Vec::new();
    for i in 0..8 {
        let sub_dir = env.dir.join(format!("p{}", i));
        std::fs::create_dir_all(&sub_dir).unwrap();
        parallel_nodes.push(json!({
            "id": format!("p{}", i),
            "title": format!("Parallel {}", i),
            "kind": "agent",
            "goal": "SLEEP 30",
            "cwd": sub_dir.to_string_lossy(),
            "isolationMode": "in-place",
            "verifyCommands": ["true"],
            "timeoutSec": 120
        }));
    }
    let wf8_spec = json!({
        "name": "8-parallel-idle-bench",
        "maxParallel": 8,
        "nodes": parallel_nodes
    });
    let res8 = env
        .req(
            "workstation.launch",
            json!({
                "goal": "8 parallel idle benchmark",
                "mode": "workflow",
                "cwd": env.dir.to_string_lossy(),
                "autonomyProfile": "A3",
                "workflowSpec": wf8_spec,
                "autoStart": true
            }),
        )
        .await;
    let tid8 = res8["taskId"]
        .as_str()
        .or_else(|| res8["task"]["id"].as_str())
        .unwrap()
        .to_string();

    // Wait until all 8 child tasks are running
    let wait_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let rows = env
            .state()
            .store
            .repos
            .workflows
            .list_workflow_nodes(&tid8)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|row| row.to_value())
            .collect::<Vec<serde_json::Value>>();
        let running_with_child = rows
            .iter()
            .filter(|r| {
                r.get("status").and_then(Value::as_str) == Some("running")
                    && r.get("childTaskId").and_then(Value::as_str).is_some()
            })
            .count();
        if running_with_child == 8 {
            break;
        }
        if Instant::now() > wait_deadline {
            panic!(
                "timed out waiting for 8 parallel nodes to start; got {}",
                running_with_child
            );
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    // Give child drivers a moment to finish initial startup reads and settle into SLEEP 30.
    // Under instrumented coverage builds (cargo-llvm-cov), spawning 8 child mock agents can
    // occasionally exceed 500ms; wait up to 5s for a quiet 500ms window before measuring
    // steady-state idle QPS (any real polling loop regression will still fail the 5s window).
    let settle_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        env.state().store.db.reset_read_count();
        tokio::time::sleep(Duration::from_millis(500)).await;
        if env.state().store.db.read_count() == 0 || Instant::now() >= settle_deadline {
            break;
        }
    }

    env.state().store.db.reset_read_count();
    workstation_server::workflow::reset_wakeup_stats();
    let window_start = Instant::now();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let window_secs = window_start.elapsed().as_secs_f64();
    let reads = env.state().store.db.read_count();
    let stats = workstation_server::workflow::wakeup_stats();
    let qps = reads as f64 / window_secs;
    eprintln!(
        "[BENCH] 8-parallel 5s idle window: reads={} ({:.2} QPS), wf_ticks={} ({:.2}/s), child_wakeups={} ({:.2}/s), cancel_wakeups={} ({:.2}/s)",
        reads,
        qps,
        stats.workflow_loop_ticks,
        stats.workflow_loop_ticks as f64 / window_secs,
        stats.child_status_wakeups,
        stats.child_status_wakeups as f64 / window_secs,
        stats.cancel_mirror_wakeups,
        stats.cancel_mirror_wakeups as f64 / window_secs,
    );

    // Acceptance criteria assertions (regressions if 500ms, 400ms, or 50ms loops are reintroduced)
    assert!(
        qps < 1.0,
        "idle SQLite read QPS must be < 1.0 with 8 parallel nodes, got {:.2} QPS ({} reads)",
        qps,
        reads
    );
    assert_eq!(
        stats.cancel_mirror_wakeups, 0,
        "cancellation timer wakeups must be 0 during idle window, got {}",
        stats.cancel_mirror_wakeups
    );
    assert_eq!(
        stats.workflow_loop_ticks, 0,
        "workflow loop ticks must be 0 during 5s idle window (30s fallback), got {}",
        stats.workflow_loop_ticks
    );
    assert_eq!(
        stats.child_status_wakeups, 0,
        "child status wakeups must be 0 during 5s idle window, got {}",
        stats.child_status_wakeups
    );

    // Cancel the 8-node workflow cleanly
    env.req("task.cancel", json!({ "taskId": tid8 })).await;
    if let Some(h) = env.handle.take() {
        h.shutdown().await;
    }
}

#[tokio::test]
async fn event_driven_cancel_propagates_immediately_to_agent_and_command() {
    let _serial = event_driven_test_lock().lock().await;
    let mut env = Env::start().await;

    // Launch a workflow with 1 long-running command node and 1 long-running agent node
    let sub_cmd = env.dir.join("cmd_dir");
    let sub_agent = env.dir.join("agent_dir");
    std::fs::create_dir_all(&sub_cmd).unwrap();
    std::fs::create_dir_all(&sub_agent).unwrap();
    let wf_spec = json!({
        "name": "cancel-latency-test",
        "maxParallel": 2,
        "nodes": [
            {
                "id": "cmd_sleep",
                "title": "Long command",
                "kind": "command",
                "command": "sleep 30",
                "cwd": sub_cmd.to_string_lossy(),
                "timeoutSec": 60
            },
            {
                "id": "agent_sleep",
                "title": "Long agent",
                "kind": "agent",
                "goal": "SLEEP 30",
                "cwd": sub_agent.to_string_lossy(),
                "isolationMode": "in-place",
                "verifyCommands": ["true"],
                "timeoutSec": 60
            }
        ]
    });
    let res = env
        .req(
            "workstation.launch",
            json!({
                "goal": "cancel latency test",
                "mode": "workflow",
                "cwd": env.dir.to_string_lossy(),
                "autonomyProfile": "A3",
                "workflowSpec": wf_spec,
                "autoStart": true
            }),
        )
        .await;
    let tid = res["taskId"].as_str().unwrap().to_string();

    // Wait until both nodes are running and agent has childTaskId
    let deadline = Instant::now() + Duration::from_secs(10);
    let child_id = loop {
        let rows = env
            .state()
            .store
            .repos
            .workflows
            .list_workflow_nodes(&tid)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|row| row.to_value())
            .collect::<Vec<serde_json::Value>>();
        let cmd_running = rows.iter().any(|r| {
            r.get("nodeId").and_then(Value::as_str) == Some("cmd_sleep")
                && r.get("status").and_then(Value::as_str) == Some("running")
        });
        let agent_cid = rows
            .iter()
            .find(|r| {
                r.get("nodeId").and_then(Value::as_str) == Some("agent_sleep")
                    && r.get("status").and_then(Value::as_str) == Some("running")
            })
            .and_then(|r| r.get("childTaskId").and_then(Value::as_str))
            .map(ToString::to_string);
        if cmd_running && let Some(cid) = agent_cid {
            break cid;
        }
        assert!(
            Instant::now() < deadline,
            "nodes failed to enter running state"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    tokio::time::sleep(Duration::from_millis(200)).await;

    // 1) Cancel single command node via cancelNode and verify fast propagation
    let t_cmd = Instant::now();
    env.req(
        "workflow.mutate",
        json!({
            "taskId": tid,
            "ops": [{ "op": "cancelNode", "nodeId": "cmd_sleep" }],
            "reason": "test fast cancel"
        }),
    )
    .await;
    loop {
        let rows = env
            .state()
            .store
            .repos
            .workflows
            .list_workflow_nodes(&tid)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|row| row.to_value())
            .collect::<Vec<serde_json::Value>>();
        let st = rows
            .iter()
            .find(|r| r.get("nodeId").and_then(Value::as_str) == Some("cmd_sleep"))
            .and_then(|r| r.get("status").and_then(Value::as_str));
        if st == Some("cancelled") {
            break;
        }
        assert!(
            t_cmd.elapsed() < Duration::from_secs(2),
            "command node did not cancel promptly; status={:?}",
            st
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let cmd_cancel_ms = t_cmd.elapsed().as_millis();
    eprintln!(
        "[BENCH] single command node cancel latency: {}ms",
        cmd_cancel_ms
    );
    assert!(
        cmd_cancel_ms < 250,
        "command node cancellation took too long: {}ms",
        cmd_cancel_ms
    );

    // 2) Cancel entire workflow and verify child agent task receives cancel_signal immediately (<20ms)
    let child_rt = env.state().supervisor.get_or_create_rt(&child_id).await;
    let mut child_cancel_rx = child_rt.cancel_tx.subscribe();
    let t_wf = Instant::now();
    env.req("task.cancel", json!({ "taskId": tid })).await;
    tokio::time::timeout(Duration::from_millis(500), async {
        let _ = child_cancel_rx.wait_for(|&v| v).await;
    })
    .await
    .expect("child agent did not receive cancel signal promptly");
    let wf_cancel_ms = t_wf.elapsed().as_millis();
    eprintln!(
        "[BENCH] workflow cancel propagation to child agent: {}ms",
        wf_cancel_ms
    );
    assert!(
        wf_cancel_ms < 100,
        "workflow cancel propagation took too long: {}ms",
        wf_cancel_ms
    );

    if let Some(h) = env.handle.take() {
        h.shutdown().await;
    }
}

#[tokio::test]
async fn active_timeout_clock_excludes_hold_states_and_times_out_accurately() {
    let t0 = tokio::time::Instant::now();
    let mut clock = ActiveTimeoutClock::new(Duration::from_millis(500));

    // Active for 200ms
    clock.on_status("running", t0);
    assert!(!clock.is_timed_out(t0 + Duration::from_millis(200)));

    // Enter waiting_gate at t0 + 200ms, stay held for 10 seconds
    clock.on_status("waiting_gate", t0 + Duration::from_millis(200));
    assert_eq!(
        clock.active_elapsed_at(t0 + Duration::from_secs(10)),
        Duration::from_millis(200)
    );
    assert!(!clock.is_timed_out(t0 + Duration::from_secs(10)));
    assert_eq!(
        clock.next_wait(t0 + Duration::from_secs(5), Duration::from_secs(30)),
        Duration::from_secs(30)
    );

    // Transition to paused at t0 + 10s, stay held for another 10 seconds
    clock.on_status("paused", t0 + Duration::from_secs(10));
    assert_eq!(
        clock.active_elapsed_at(t0 + Duration::from_secs(20)),
        Duration::from_millis(200)
    );
    assert!(!clock.is_timed_out(t0 + Duration::from_secs(20)));

    // Resume running at t0 + 20s: remaining active budget is 300ms
    clock.on_status("running", t0 + Duration::from_secs(20));
    assert_eq!(
        clock.next_wait(t0 + Duration::from_secs(20), Duration::from_secs(30)),
        Duration::from_millis(300)
    );
    assert!(!clock.is_timed_out(t0 + Duration::from_secs(20) + Duration::from_millis(299)));
    assert!(clock.is_timed_out(t0 + Duration::from_secs(20) + Duration::from_millis(300)));
}

#[tokio::test]
async fn workflow_steer_prompt_wakes_loop_immediately() {
    let _serial = event_driven_test_lock().lock().await;
    let mut env = Env::start().await;

    // Launch a workflow with a gate node so run_workflow_loop is alive and parked in tokio::select!
    let wf_spec = json!({
        "name": "steer-wake-test",
        "maxParallel": 1,
        "nodes": [
            {
                "id": "g1",
                "title": "Approval",
                "kind": "gate",
                "goal": "Approve to continue"
            }
        ]
    });
    let res = env
        .req(
            "workstation.launch",
            json!({
                "goal": "steer wakeup test",
                "mode": "workflow",
                "cwd": env.dir.to_string_lossy(),
                "autonomyProfile": "A3",
                "workflowSpec": wf_spec,
                "autoStart": true
            }),
        )
        .await;
    let tid = res["taskId"].as_str().unwrap().to_string();

    // Wait until workflow enters waiting_gate
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(Some(t)) = env.state().store.repos.tasks.get_task(&tid).await
            && t.status == "waiting_gate"
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "workflow did not reach waiting_gate"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;

    workstation_server::workflow::reset_wakeup_stats();
    let t0 = Instant::now();
    let steer_res = env
        .req(
            "prompt.submit",
            json!({
                "taskId": tid,
                "text": "prefer minimal diff",
                "mode": "steer"
            }),
        )
        .await;
    assert_eq!(steer_res["status"], "queued_for_next_node");

    // Loop should wake immediately via rt.wf_notify.notify_waiters() without waiting for 30s fallback
    let wake_deadline = Instant::now() + Duration::from_millis(500);
    while workstation_server::workflow::wakeup_stats().workflow_loop_ticks == 0 {
        assert!(
            Instant::now() < wake_deadline,
            "run_workflow_loop did not wake promptly after workflow steer prompt.submit"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    eprintln!(
        "[BENCH] workflow steer wakeup latency: {}ms",
        t0.elapsed().as_millis()
    );

    env.req("task.cancel", json!({ "taskId": tid })).await;
    if let Some(h) = env.handle.take() {
        h.shutdown().await;
    }
}
