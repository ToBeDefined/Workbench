//! End-to-end integration tests for real driver usage ingestion (`omp-rpc` `get_session_stats`
//! and ACP `usage_update`), run token persistence, session/autonomy spend accounting without
//! double-counting, unknown-cost handling, and workflow budget gate triggering.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use workstation_server::ServerConfig;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::{ServerHandle, start_server};

const FAKE_OMP_USAGE_PY: &str = r#"#!/usr/bin/env python3
import sys, json, os

cwd = os.getcwd()
plan_path = os.path.join(cwd, ".usage-plan.json")
plan = {}
if os.path.exists(plan_path):
    with open(plan_path) as f:
        plan = json.load(f)

def send(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()

send({"type": "ready"})

turn_idx = 0
cum_in = 0
cum_out = 0
cum_reason = 0
cum_cache_r = 0
cum_cache_w = 0
cum_total = 0
cum_cost = 0.0
cost_known = True
ctx_used = 0
ctx_size = 200000

turns_cfg = plan.get("turns", [])

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    try:
        m = json.loads(raw)
    except Exception:
        continue
    t = m.get("type")
    mid = m.get("id")

    if t == "negotiate_protocol":
        send({"type": "response", "id": mid, "success": True, "data": {"protocolVersion": 2}})
    elif t == "get_state":
        send({
            "type": "response",
            "id": mid,
            "success": True,
            "data": {
                "isSettled": True,
                "isStreaming": False,
                "hasPendingAsyncWork": False,
                "queuedMessageCount": 0,
            },
        })
    elif t == "get_session_stats":
        data = {
            "sessionId": "mock-omp-sess",
            "tokens": {
                "input": cum_in,
                "output": cum_out,
                "reasoning": cum_reason,
                "cacheRead": cum_cache_r,
                "cacheWrite": cum_cache_w,
                "total": cum_total,
            },
            "contextUsage": {
                "tokens": ctx_used,
                "contextWindow": ctx_size,
            },
        }
        if cost_known:
            data["cost"] = cum_cost
        else:
            data["cost"] = None
        send({"type": "response", "id": mid, "success": True, "data": data})
    elif t == "abort":
        send({"type": "response", "id": mid, "success": True})
    elif t == "prompt":
        send({"type": "response", "id": mid, "success": True, "data": {"agentInvoked": True}})
        cfg = turns_cfg[turn_idx] if turn_idx < len(turns_cfg) else (turns_cfg[-1] if turns_cfg else {})
        turn_idx += 1

        # Apply configured cumulative or incremental stats
        cum_in += int(cfg.get("input", 1000))
        cum_out += int(cfg.get("output", 200))
        cum_reason += int(cfg.get("reasoning", 50))
        cum_cache_r += int(cfg.get("cacheRead", 100))
        cum_cache_w += int(cfg.get("cacheWrite", 50))
        cum_total = cum_in + cum_out + cum_reason + cum_cache_r + cum_cache_w

        if "cost" in cfg and cfg["cost"] is None:
            cost_known = False
        elif "cost" in cfg:
            cost_known = True
            cum_cost += float(cfg["cost"])
        else:
            cost_known = True
            cum_cost += 0.025

        ctx_used = int(cfg.get("contextUsed", 12000 * turn_idx))
        ctx_size = int(cfg.get("contextSize", 200000))

        if "writeFile" in cfg:
            wf = cfg["writeFile"]
            with open(os.path.join(cwd, wf["name"]), "w") as f:
                f.write(wf["content"])

        send({"type": "agent_start"})
        send({
            "type": "message_end",
            "message": {
                "role": "assistant",
                "content": [{"type": "text", "text": f"turn {turn_idx} complete"}],
                "usage": {"totalTokens": int(cfg.get("messageTokens", 999))},
            },
        })
        send({
            "type": "prompt_result",
            "id": mid,
            "agentInvoked": True,
            "status": "completed",
            "sessionSettled": True,
        })
"#;

const FAKE_ACP_USAGE_PY: &str = r#"#!/usr/bin/env python3
import sys, json, os

def send(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()

session_id = "acp-parent-sess-1"

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    try:
        m = json.loads(raw)
    except Exception:
        continue
    method = m.get("method")
    mid = m.get("id")

    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1}})
    elif method in ("session/new", "session/load"):
        send({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": session_id}})
    elif method == "session/prompt":
        # 1. Parent usage_update #1
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "usage_update",
                    "used": 53000,
                    "size": 200000,
                    "cost": {"amount": 0.045, "currency": "USD"},
                },
            },
        })
        # 2. Child subagent usage_update (MUST NOT be added to parent session totals!)
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "acp-child-subagent-99",
                "update": {
                    "sessionUpdate": "usage_update",
                    "used": 99000,
                    "size": 200000,
                    "cost": {"amount": 9.99, "currency": "USD"},
                },
            },
        })
        # 3. Parent usage_update #2 (cumulative cost 0.060 => delta 0.015, delta used 7000)
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "usage_update",
                    "used": 60000,
                    "size": 200000,
                    "cost": {"amount": 0.060, "currency": "USD"},
                },
            },
        })
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "ACP turn completed"},
                },
            },
        })
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}})
    elif method == "session/cancel":
        pass
"#;

fn run_git(cwd: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write_executable(path: &Path, content: &str) {
    std::fs::write(path, content).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

struct UsageTestEnv {
    _tmp: tempfile::TempDir,
    repo: PathBuf,
    acp_bin: PathBuf,
    handle: Option<ServerHandle>,
    rpc: Arc<RpcPipe>,
}

impl UsageTestEnv {
    async fn start() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&repo).unwrap();

        let fake_omp = tmp.path().join("fake-omp");
        write_executable(&fake_omp, FAKE_OMP_USAGE_PY);

        let acp_bin = tmp.path().join("claude-code-acp");
        write_executable(&acp_bin, FAKE_ACP_USAGE_PY);

        run_git(&repo, &["init", "-q"]);
        run_git(&repo, &["config", "user.email", "test@workstation.local"]);
        run_git(&repo, &["config", "user.name", "Test"]);
        write_executable(
            &repo.join("verify.sh"),
            "#!/bin/sh\ntest -f result.txt && grep -qx '42' result.txt\n",
        );
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-qm", "init"]);

        let sock = tmp.path().join("ws.sock");
        let cfg = ServerConfig {
            home,
            socket_path: sock.clone(),
            omp_bin: Some(fake_omp.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let handle = start_server(cfg).await.expect("start workstation-server");
        let rpc = Arc::new(RpcPipe::connect(&sock).await.unwrap());
        Self {
            _tmp: tmp,
            repo,
            acp_bin,
            handle: Some(handle),
            rpc,
        }
    }

    fn set_plan(&self, plan: Value) {
        std::fs::write(
            self.repo.join(".usage-plan.json"),
            serde_json::to_string_pretty(&plan).unwrap(),
        )
        .unwrap();
    }

    async fn wait_status(&self, task_id: &str, targets: &[&str], timeout_secs: u64) -> Value {
        let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);
        while std::time::Instant::now() < deadline {
            let m = self
                .rpc
                .request("workstation.mission", json!({ "taskId": task_id }), 5_000)
                .await
                .unwrap();
            let st = m["task"]["status"].as_str().unwrap_or("");
            if targets.contains(&st) {
                return m;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        let m = self
            .rpc
            .request("workstation.mission", json!({ "taskId": task_id }), 5_000)
            .await
            .unwrap();
        panic!(
            "timed out waiting for task {} in {:?}, got status={:?}",
            task_id, targets, m["task"]["status"]
        );
    }

    async fn wait_ready_with_runs(
        &self,
        task_id: &str,
        min_runs: usize,
        timeout_secs: u64,
    ) -> Value {
        let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);
        while std::time::Instant::now() < deadline {
            let m = self
                .rpc
                .request("workstation.mission", json!({ "taskId": task_id }), 5_000)
                .await
                .unwrap();
            let runs = m["runs"].as_array().map(|r| r.len()).unwrap_or(0);
            let newest_done = m["runs"]
                .as_array()
                .and_then(|r| r.first())
                .and_then(|r| r.get("status"))
                .and_then(Value::as_str)
                == Some("completed");
            if m["task"]["status"] == "ready" && runs >= min_runs && newest_done {
                return m;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        let m = self
            .rpc
            .request("workstation.mission", json!({ "taskId": task_id }), 5_000)
            .await
            .unwrap();
        panic!(
            "timed out waiting for task {task_id} to reach ready with >= {min_runs} completed runs; current={m}"
        );
    }

    async fn stop(mut self) {
        if let Some(h) = self.handle.take() {
            h.shutdown().await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn omp_session_mode_two_turns_persists_tokens_cost_and_context_without_double_counting() {
    let env = UsageTestEnv::start().await;
    env.set_plan(json!({
        "turns": [
            { "input": 1000, "output": 200, "reasoning": 50, "cacheRead": 100, "cacheWrite": 50, "cost": 0.025, "contextUsed": 12000, "contextSize": 200000 },
            { "input": 1200, "output": 300, "reasoning": 50, "cacheRead": 150, "cacheWrite": 0, "cost": 0.035, "contextUsed": 24000, "contextSize": 200000 }
        ]
    }));

    let launched = env
        .rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "First session turn",
                "mode": "session",
                "cwd": env.repo.to_string_lossy(),
                "isolationMode": "in-place",
            }),
            15_000,
        )
        .await
        .expect("launch session task");
    let tid = launched["taskId"].as_str().unwrap().to_string();

    // Wait for Turn 1 to settle back to ready
    let m1 = env.wait_ready_with_runs(&tid, 1, 15).await;
    assert_eq!(m1["budget"]["totalTokens"], 1400);
    assert_eq!(m1["budget"]["costKnown"], true);
    assert_eq!(m1["budget"]["contextUsed"], 12000);
    assert_eq!(m1["budget"]["contextSize"], 200000);
    let spent1 = m1["task"]["spentUsd"].as_f64().unwrap();
    assert!((spent1 - 0.025).abs() < 1e-6, "turn 1 spent={spent1}");
    let runs1 = m1["runs"].as_array().unwrap();
    assert_eq!(runs1.len(), 1);
    assert_eq!(runs1[0]["tokens"], 1400);
    assert!((runs1[0]["costUsd"].as_f64().unwrap() - 0.025).abs() < 1e-6);

    // Send Turn 2 via prompt.submit in session mode
    env.rpc
        .request(
            "prompt.submit",
            json!({ "taskId": tid, "text": "Second session turn" }),
            10_000,
        )
        .await
        .expect("send second turn");

    // Wait until 2 completed runs exist and task is ready again
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let m2 = loop {
        let m = env
            .rpc
            .request("workstation.mission", json!({ "taskId": tid }), 5_000)
            .await
            .unwrap();
        let runs = m["runs"].as_array().unwrap();
        if m["task"]["status"] == "ready" && runs.len() >= 2 && runs[0]["status"] == "completed" {
            break m;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for second session turn"
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
    };

    let spent2 = m2["task"]["spentUsd"].as_f64().unwrap();
    assert!(
        (spent2 - 0.060).abs() < 1e-6,
        "expected cumulative spent 0.060 without double-counting, got {spent2}"
    );
    assert_eq!(m2["budget"]["totalTokens"], 3100);
    assert_eq!(m2["budget"]["costKnown"], true);
    assert_eq!(m2["budget"]["contextUsed"], 24000);
    assert_eq!(m2["budget"]["contextSize"], 200000);

    // Runs are ordered newest first: runs[0] is turn 2 (delta 1700, 0.035), runs[1] is turn 1 (1400, 0.025)
    let runs2 = m2["runs"].as_array().unwrap();
    assert_eq!(runs2[0]["tokens"], 1700);
    assert!((runs2[0]["costUsd"].as_f64().unwrap() - 0.035).abs() < 1e-6);
    assert_eq!(runs2[1]["tokens"], 1400);
    assert!((runs2[1]["costUsd"].as_f64().unwrap() - 0.025).abs() < 1e-6);

    let ov = env
        .rpc
        .request("workstation.overview", json!({}), 5_000)
        .await
        .unwrap();
    let item = ov["missions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == tid)
        .expect("task in overview");
    assert_eq!(item["costKnown"], true);
    assert!((item["spentUsd"].as_f64().unwrap() - 0.060).abs() < 1e-6);

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn omp_autonomy_mode_two_turns_and_unknown_cost_behavior() {
    let env = UsageTestEnv::start().await;

    // Part A: Autonomy mode across 2 consecutive turns (turn 1 fails verify, turn 2 fixes result.txt)
    env.set_plan(json!({
        "turns": [
            { "input": 800, "output": 200, "reasoning": 0, "cacheRead": 0, "cacheWrite": 0, "cost": 0.04, "contextUsed": 10000, "contextSize": 100000, "writeFile": { "name": "result.txt", "content": "wrong\n" } },
            { "input": 1500, "output": 500, "reasoning": 0, "cacheRead": 0, "cacheWrite": 0, "cost": 0.06, "contextUsed": 85000, "contextSize": 100000, "writeFile": { "name": "result.txt", "content": "42\n" } }
        ]
    }));

    let launched = env
        .rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "Fix result.txt to 42",
                "mode": "autonomy",
                "cwd": env.repo.to_string_lossy(),
                "isolationMode": "in-place",
                "verifyCommands": ["./verify.sh"],
            }),
            15_000,
        )
        .await
        .expect("launch autonomy task");
    let tid = launched["taskId"].as_str().unwrap().to_string();

    let m = env.wait_status(&tid, &["done"], 20).await;
    let spent = m["task"]["spentUsd"].as_f64().unwrap();
    assert!(
        (spent - 0.10).abs() < 1e-6,
        "expected autonomy total spent 0.10 without double-counting, got {spent}"
    );
    assert_eq!(m["budget"]["totalTokens"], 3000);
    assert_eq!(m["budget"]["costKnown"], true);
    assert_eq!(m["budget"]["contextUsed"], 85000);
    assert_eq!(m["budget"]["contextSize"], 100000);
    let runs = m["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0]["tokens"], 2000);
    assert!((runs[0]["costUsd"].as_f64().unwrap() - 0.06).abs() < 1e-6);
    assert_eq!(runs[1]["tokens"], 1000);
    assert!((runs[1]["costUsd"].as_f64().unwrap() - 0.04).abs() < 1e-6);

    // Part B: Local/zero-billing model omitting cost -> costKnown must be false, tokens & context still persisted
    env.set_plan(json!({
        "turns": [
            { "input": 700, "output": 200, "reasoning": 0, "cacheRead": 0, "cacheWrite": 0, "cost": null, "contextUsed": 9000, "contextSize": 128000 }
        ]
    }));
    let launched_u = env
        .rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "Unknown cost model turn",
                "mode": "session",
                "cwd": env.repo.to_string_lossy(),
                "isolationMode": "in-place",
            }),
            15_000,
        )
        .await
        .expect("launch unknown-cost task");
    let tid_u = launched_u["taskId"].as_str().unwrap().to_string();
    let mu = env.wait_ready_with_runs(&tid_u, 1, 15).await;
    assert_eq!(mu["budget"]["costKnown"], false);
    assert_eq!(mu["budget"]["totalTokens"], 900);
    assert_eq!(mu["budget"]["contextUsed"], 9000);
    assert_eq!(mu["budget"]["contextSize"], 128000);
    assert_eq!(mu["task"]["spentUsd"].as_f64().unwrap(), 0.0);

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn acp_usage_update_ignores_subagent_and_updates_mission_budget() {
    let env = UsageTestEnv::start().await;
    let launched = env
        .rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "ACP usage_update test",
                "mode": "session",
                "driverKind": "acp",
                "driverCommand": env.acp_bin.to_string_lossy(),
                "cwd": env.repo.to_string_lossy(),
                "isolationMode": "in-place",
            }),
            15_000,
        )
        .await
        .expect("launch ACP session task");
    let tid = launched["taskId"].as_str().unwrap().to_string();

    let m = env.wait_ready_with_runs(&tid, 1, 15).await;
    let spent = m["task"]["spentUsd"].as_f64().unwrap();
    assert!(
        (spent - 0.060).abs() < 1e-6,
        "expected ACP spent 0.060 (ignoring child subagent 9.99), got {spent}"
    );
    assert_eq!(m["budget"]["costKnown"], true);
    assert_eq!(m["budget"]["totalTokens"], 60000);
    assert_eq!(m["budget"]["contextUsed"], 60000);
    assert_eq!(m["budget"]["contextSize"], 200000);
    let runs = m["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["tokens"], 60000);
    assert!((runs[0]["costUsd"].as_f64().unwrap() - 0.060).abs() < 1e-6);

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workflow_budget_gate_triggers_from_real_child_driver_spend() {
    let env = UsageTestEnv::start().await;
    env.set_plan(json!({
        "turns": [
            { "input": 1000, "output": 500, "reasoning": 0, "cacheRead": 0, "cacheWrite": 0, "cost": 0.08, "contextUsed": 15000, "contextSize": 200000, "writeFile": { "name": "result.txt", "content": "42\n" } }
        ]
    }));

    let launched = env
        .rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "Workflow budget gate test",
                "mode": "workflow",
                "cwd": env.repo.to_string_lossy(),
                "isolationMode": "in-place",
                "budgetUsd": 0.05,
                "verifyCommands": ["./verify.sh"],
                "workflowSpec": {
                    "name": "budget-gate-wf",
                    "maxParallel": 1,
                    "nodes": [
                        { "id": "n1", "title": "First step", "kind": "agent", "goal": "Write result.txt", "deps": [] },
                        { "id": "n2", "title": "Second step", "kind": "agent", "goal": "Should pause on budget", "deps": ["n1"] }
                    ]
                }
            }),
            15_000,
        )
        .await
        .expect("launch workflow task");
    let wf_tid = launched["taskId"].as_str().unwrap().to_string();

    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let budget_gate = loop {
        let m = env
            .rpc
            .request("workstation.mission", json!({ "taskId": wf_tid }), 5_000)
            .await
            .unwrap();
        if let Some(gates) = m["openGates"].as_array()
            && let Some(bg) = gates.iter().find(|g| g["kind"] == "budget")
        {
            break bg.clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for workflow budget gate; mission={}",
            m
        );
        tokio::time::sleep(Duration::from_millis(120)).await;
    };

    assert_eq!(budget_gate["kind"], "budget");
    assert!(
        budget_gate["summary"]
            .as_str()
            .unwrap_or("")
            .contains("$0.0800"),
        "expected budget gate summary to report real $0.0800 spend, got {:?}",
        budget_gate["summary"]
    );

    env.stop().await;
}
