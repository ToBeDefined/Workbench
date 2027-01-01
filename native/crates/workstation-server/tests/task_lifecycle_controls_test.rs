use ed25519_dalek::{Signer, SigningKey};
use futures::SinkExt;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::{ServerHandle, start_server};
use workstation_server::{ServerConfig, types::*};

const FAKE_OMP_LIFECYCLE_PY: &str = r#"#!/usr/bin/env python3
import sys, json, os

args = sys.argv[1:]
cwd = "."
if "--cwd" in args:
    cwd = args[args.index("--cwd") + 1]
cfg_p = os.path.join(cwd, ".fake-plan.json")
calls_p = os.path.join(cwd, ".fake-calls")

def load_cfg():
    return json.load(open(cfg_p)) if os.path.exists(cfg_p) else {"mode": "ok"}

def get_calls():
    try:
        return int(open(calls_p).read().strip())
    except Exception:
        return 0

def inc_calls():
    n = get_calls() + 1
    open(calls_p, "w").write(str(n))
    return n

def send(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()

def write_file(name, content):
    with open(os.path.join(cwd, name), "w") as f:
        f.write(content)

send({"type": "ready", "sessionId": "fake-lifecycle-session"})

blocked_pid = None

def finish_turn(pid, status="completed"):
    send({"type": "prompt_result", "id": pid, "status": status, "sessionSettled": True})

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
        continue
    if t == "get_state":
        send({"type": "response", "id": mid, "success": True, "data": {"isSettled": True, "isStreaming": False, "hasPendingAsyncWork": False, "queuedMessageCount": 0}})
        continue
    if t == "abort":
        send({"type": "response", "id": mid, "success": True})
        if blocked_pid is not None:
            pid = blocked_pid
            blocked_pid = None
            finish_turn(pid, "aborted")
        continue
    if t == "steer":
        send({"type": "response", "id": mid, "success": True})
        continue
    if t == "prompt":
        pid = mid
        send({"type": "response", "id": mid, "success": True})
        cfg = load_cfg()
        mode = cfg.get("mode", "ok")
        n = inc_calls()
        if mode == "block_turn1_then_ok":
            if n == 1:
                write_file(".turn1-started", "yes\n")
                blocked_pid = pid
                send({"type": "agent_start"})
            else:
                write_file("result.txt", "42\n")
                send({"type": "agent_start"})
                send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": f"turn {n} completed"}]}})
                finish_turn(pid)
        elif mode == "fail_always":
            write_file("result.txt", "0\n")
            send({"type": "agent_start"})
            send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": f"failed attempt {n}"}]}})
            finish_turn(pid)
        else:
            write_file("result.txt", "42\n")
            send({"type": "agent_start"})
            send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": f"ok turn {n}"}]}})
            finish_turn(pid)
"#;

struct TestEnv {
    _tmp: tempfile::TempDir,
    repo: PathBuf,
    handle: Option<ServerHandle>,
    rpc: Arc<RpcPipe>,
}

impl TestEnv {
    async fn start(wss: bool) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let sock = tmp.path().join("workstation.sock");
        std::fs::create_dir_all(&home).unwrap();
        let fake_omp = tmp.path().join("fake-omp.py");
        std::fs::write(&fake_omp, FAKE_OMP_LIFECYCLE_PY).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake_omp, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        write_verify_sh(&repo);
        std::fs::write(repo.join("result.txt"), "0\n").unwrap();

        let cfg = ServerConfig {
            home,
            socket_path: sock.clone(),
            omp_bin: Some(fake_omp.to_string_lossy().into_owned()),
            wss_bind: if wss {
                Some("127.0.0.1:0".into())
            } else {
                None
            },
            wss_plain_loopback: true,
            remote_enabled: wss,
            ..Default::default()
        };
        let handle = start_server(cfg).await.expect("start workstation-server");
        let rpc = Arc::new(RpcPipe::connect(&sock).await.unwrap());
        Self {
            _tmp: tmp,
            repo,
            handle: Some(handle),
            rpc,
        }
    }

    fn set_scenario(&self, mode: &str) {
        std::fs::write(
            self.repo.join(".fake-plan.json"),
            serde_json::to_string(&json!({ "mode": mode })).unwrap(),
        )
        .unwrap();
    }

    fn reset_markers(&self) {
        let _ = std::fs::remove_file(self.repo.join(".fake-calls"));
        let _ = std::fs::remove_file(self.repo.join(".turn1-started"));
        std::fs::write(self.repo.join("result.txt"), "0\n").unwrap();
    }

    fn call_count(&self) -> usize {
        std::fs::read_to_string(self.repo.join(".fake-calls"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    }

    async fn wait_file(&self, name: &str, timeout_secs: u64) {
        let path = self.repo.join(name);
        let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);
        while std::time::Instant::now() < deadline {
            if path.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        panic!("timed out waiting for {}", path.display());
    }

    async fn launch(&self, mut params: Value) -> RpcResult<Value> {
        if params.get("goal").is_none() {
            params["goal"] = json!("make result.txt equal 42");
        }
        if params.get("cwd").is_none() {
            params["cwd"] = json!(self.repo.to_string_lossy());
        }
        if params.get("isolationMode").is_none() {
            params["isolationMode"] = json!("in-place");
        }
        self.rpc.request("workstation.launch", params, 15_000).await
    }

    async fn wait_status(&self, task_id: &str, targets: &[&str], timeout_secs: u64) -> Value {
        let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);
        while std::time::Instant::now() < deadline {
            let m = self
                .rpc
                .request("workstation.mission", json!({ "taskId": task_id }), 5_000)
                .await
                .unwrap();
            let st = m
                .get("task")
                .and_then(|t| t.get("status"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if targets.contains(&st) {
                return m;
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        let m = self
            .rpc
            .request("workstation.mission", json!({ "taskId": task_id }), 5_000)
            .await
            .unwrap();
        panic!(
            "timed out waiting for task {} in {:?}, last status={:?}",
            task_id,
            targets,
            m["task"]["status"].as_str()
        );
    }

    async fn event_types(&self, task_id: &str) -> Vec<String> {
        let evs = self
            .rpc
            .request(
                "context.events",
                json!({ "taskId": task_id, "limit": 200 }),
                5_000,
            )
            .await
            .unwrap();
        evs["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e.get("type").and_then(Value::as_str).map(String::from))
            .collect()
    }

    async fn stop(mut self) {
        if let Some(h) = self.handle.take() {
            h.shutdown().await;
        }
    }
}

fn write_verify_sh(dir: &Path) {
    let p = dir.join("verify.sh");
    std::fs::write(&p, "#!/bin/sh\ngrep -qx '42' result.txt\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn b64url(b: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn make_dpop_jwt(sk: &SigningKey, jwk: &Value, htm: &str, htu: &str, jti: &str) -> String {
    let hdr = json!({ "typ": "dpop+jwt", "alg": "EdDSA", "jwk": jwk });
    let iat = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let body = json!({ "htm": htm, "htu": htu, "iat": iat, "jti": jti });
    let input = format!(
        "{}.{}",
        b64url(serde_json::to_string(&hdr).unwrap().as_bytes()),
        b64url(serde_json::to_string(&body).unwrap().as_bytes())
    );
    let sig = sk.sign(input.as_bytes());
    format!("{}.{}", input, b64url(&sig.to_bytes()))
}

async fn recv_text<S>(ws: &mut S) -> String
where
    S: futures::Stream<
            Item = Result<
                tokio_tungstenite::tungstenite::Message,
                tokio_tungstenite::tungstenite::Error,
            >,
        > + Unpin,
{
    use futures::StreamExt;
    while let Some(Ok(m)) = ws.next().await {
        if let tokio_tungstenite::tungstenite::Message::Text(t) = m {
            return t.to_string();
        }
    }
    panic!("websocket closed before text response");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turn_interrupt_pauses_autonomy_task_and_readies_session_task() {
    let env = TestEnv::start(false).await;

    // 1. Autonomy task: turn.interrupt stops active turn and transitions cleanly to paused
    env.reset_markers();
    env.set_scenario("block_turn1_then_ok");
    let launched = env
        .launch(json!({
            "mode": "autonomy",
            "verifyCommands": ["./verify.sh"],
            "maxAttempts": 3
        }))
        .await
        .unwrap();
    let tid = launched["taskId"].as_str().unwrap().to_string();
    env.wait_file(".turn1-started", 15).await;

    let intr = env
        .rpc
        .request("turn.interrupt", json!({ "taskId": tid }), 10_000)
        .await
        .unwrap();
    assert_eq!(intr["status"].as_str(), Some("paused"));

    let mission = env.wait_status(&tid, &["paused"], 10).await;
    assert_eq!(mission["phaseText"].as_str(), Some("已暂停"));

    // Confirm no auto-next-turn is triggered and no task_cancelled event is emitted
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        env.call_count(),
        1,
        "turn.interrupt must not auto-start another turn"
    );
    let types = env.event_types(&tid).await;
    assert!(
        !types.iter().any(|t| t == "task_cancelled"),
        "turn.interrupt must not emit task_cancelled: {:?}",
        types
    );

    // Release workspace lease before starting session task on the same in-place repo
    env.rpc
        .request("task.cancel", json!({ "taskId": tid }), 10_000)
        .await
        .unwrap();
    env.wait_status(&tid, &["cancelled"], 10).await;

    // 2. Session task: turn.interrupt stops active turn and transitions to ready
    env.reset_markers();
    env.set_scenario("block_turn1_then_ok");
    let s_launched = env
        .launch(json!({
            "mode": "session",
            "goal": "interactive session"
        }))
        .await
        .unwrap();
    let sid = s_launched["taskId"].as_str().unwrap().to_string();
    env.rpc
        .request(
            "prompt.submit",
            json!({ "taskId": sid, "text": "start turn 1" }),
            10_000,
        )
        .await
        .unwrap();
    env.wait_file(".turn1-started", 15).await;

    let s_intr = env
        .rpc
        .request("turn.interrupt", json!({ "taskId": sid }), 10_000)
        .await
        .unwrap();
    assert_eq!(s_intr["status"].as_str(), Some("ready"));
    env.wait_status(&sid, &["ready"], 10).await;

    let s_types = env.event_types(&sid).await;
    assert!(
        !s_types.iter().any(|t| t == "task_cancelled"),
        "session turn.interrupt must not emit task_cancelled: {:?}",
        s_types
    );

    // Session remains usable for follow-up prompt.submit
    env.rpc
        .request(
            "prompt.submit",
            json!({ "taskId": sid, "text": "continue after interrupt" }),
            10_000,
        )
        .await
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while env.call_count() < 2 && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    env.wait_status(&sid, &["ready"], 15).await;
    assert!(
        env.call_count() >= 2,
        "session should process follow-up turn after interrupt"
    );

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn task_pause_and_resume_preserve_session_and_reject_invalid_states() {
    let env = TestEnv::start(false).await;
    env.reset_markers();
    env.set_scenario("block_turn1_then_ok");

    let launched = env
        .launch(json!({
            "mode": "autonomy",
            "verifyCommands": ["./verify.sh"],
            "maxAttempts": 3
        }))
        .await
        .unwrap();
    let tid = launched["taskId"].as_str().unwrap().to_string();
    env.wait_file(".turn1-started", 15).await;

    let paused = env
        .rpc
        .request("task.pause", json!({ "taskId": tid }), 10_000)
        .await
        .unwrap();
    assert_eq!(paused["status"].as_str(), Some("paused"));
    env.wait_status(&tid, &["paused"], 10).await;

    let types = env.event_types(&tid).await;
    assert!(
        !types.iter().any(|t| t == "task_cancelled"),
        "task.pause must not emit task_cancelled: {:?}",
        types
    );
    assert!(
        types.iter().any(|t| t == "task_paused"),
        "task.pause must emit task_paused: {:?}",
        types
    );

    // Resume from paused -> runs next turn and completes
    let resumed = env
        .rpc
        .request("task.resume", json!({ "taskId": tid }), 10_000)
        .await
        .unwrap();
    assert!(
        matches!(resumed["status"].as_str(), Some("ready" | "running")),
        "unexpected resume status: {:?}",
        resumed["status"]
    );
    env.wait_status(&tid, &["done"], 15).await;

    // Resuming a non-paused (done) task must fail with invalid_task_state
    let err = env
        .rpc
        .request("task.resume", json!({ "taskId": tid }), 5_000)
        .await
        .unwrap_err();
    assert_eq!(err.code, "INVALID_INPUT");
    assert_eq!(err.reason_code.as_deref(), Some("invalid_task_state"));

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn task_retry_resets_failure_counters_and_increments_max_attempts() {
    let env = TestEnv::start(false).await;
    env.reset_markers();
    env.set_scenario("fail_always");

    let launched = env
        .launch(json!({
            "mode": "autonomy",
            "verifyCommands": ["./verify.sh"],
            "maxAttempts": 1
        }))
        .await
        .unwrap();
    let tid = launched["taskId"].as_str().unwrap().to_string();

    let failed_mission = env
        .wait_status(&tid, &["failed", "stagnated", "budget_exhausted"], 15)
        .await;
    let initial_max = failed_mission["task"]["maxAttempts"].as_i64().unwrap();
    assert_eq!(initial_max, 1);

    // Now make the next turn succeed and invoke task.retry
    env.set_scenario("ok");
    let retried = env
        .rpc
        .request("task.retry", json!({ "taskId": tid }), 10_000)
        .await
        .unwrap();
    assert!(
        matches!(retried["status"].as_str(), Some("ready" | "running")),
        "unexpected retry status: {:?}",
        retried["status"]
    );
    assert!(
        retried["task"]["maxAttempts"].as_i64().unwrap() > initial_max,
        "task.retry must increment maxAttempts when attempt >= maxAttempts"
    );

    let done_mission = env.wait_status(&tid, &["done"], 15).await;
    assert_eq!(done_mission["task"]["status"].as_str(), Some("done"));
    assert_eq!(done_mission["task"]["repeatFailCount"].as_i64(), Some(0));
    assert!(
        done_mission["task"]["failureSig"]
            .as_str()
            .unwrap_or("")
            .is_empty(),
        "failureSig must be cleared: {:?}",
        done_mission["task"]["failureSig"]
    );

    // Retrying a done task must fail with invalid_task_state
    let err = env
        .rpc
        .request("task.retry", json!({ "taskId": tid }), 5_000)
        .await
        .unwrap_err();
    assert_eq!(err.code, "INVALID_INPUT");
    assert_eq!(err.reason_code.as_deref(), Some("invalid_task_state"));

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn task_archive_and_restore_visibility_and_active_guard() {
    let env = TestEnv::start(false).await;

    // 1. Active task cannot be archived
    env.reset_markers();
    env.set_scenario("block_turn1_then_ok");
    let active = env
        .launch(json!({
            "mode": "autonomy",
            "verifyCommands": ["./verify.sh"],
            "maxAttempts": 2
        }))
        .await
        .unwrap();
    let active_tid = active["taskId"].as_str().unwrap().to_string();
    env.wait_file(".turn1-started", 15).await;

    let err = env
        .rpc
        .request(
            "task.archive",
            json!({ "taskId": active_tid, "archived": true }),
            5_000,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "INVALID_INPUT");
    assert_eq!(err.reason_code.as_deref(), Some("invalid_task_state"));

    // Cancel the active task so it becomes terminal
    env.rpc
        .request("task.cancel", json!({ "taskId": active_tid }), 10_000)
        .await
        .unwrap();
    env.wait_status(&active_tid, &["cancelled"], 10).await;

    // 2. Archive terminal task (non-destructive: preserves status = "cancelled")
    let archived = env
        .rpc
        .request(
            "task.archive",
            json!({ "taskId": active_tid, "archived": true }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(archived["archived"].as_bool(), Some(true));
    assert!(archived["archivedAt"].as_i64().is_some());
    assert_eq!(archived["task"]["status"].as_str(), Some("cancelled"));

    // Hidden from default task.list and workstation.overview
    let default_list = env
        .rpc
        .request("task.list", json!({}), 5_000)
        .await
        .unwrap();
    assert!(
        !default_list["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"].as_str() == Some(active_tid.as_str())),
        "archived task must be hidden from default task.list"
    );
    let default_ov = env
        .rpc
        .request("workstation.overview", json!({}), 5_000)
        .await
        .unwrap();
    assert!(
        !default_ov["missions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"].as_str() == Some(active_tid.as_str())),
        "archived task must be hidden from default workstation.overview"
    );

    // Visible when includeArchived or archivedOnly is passed
    let archived_only = env
        .rpc
        .request("task.list", json!({ "archivedOnly": true }), 5_000)
        .await
        .unwrap();
    assert!(
        archived_only["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"].as_str() == Some(active_tid.as_str())),
        "archived task must appear in task.list(archivedOnly: true)"
    );
    let inc_ov = env
        .rpc
        .request(
            "workstation.overview",
            json!({ "includeArchived": true }),
            5_000,
        )
        .await
        .unwrap();
    assert!(
        inc_ov["missions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"].as_str() == Some(active_tid.as_str()) && m["archivedAt"].is_i64()),
        "archived task must appear in workstation.overview(includeArchived: true)"
    );

    // 3. Restore (archived: false) -> clears archivedAt, preserves status, reappears in default views
    let restored = env
        .rpc
        .request(
            "task.archive",
            json!({ "taskId": active_tid, "archived": false }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(restored["archived"].as_bool(), Some(false));
    assert!(restored["archivedAt"].is_null());
    assert_eq!(restored["task"]["status"].as_str(), Some("cancelled"));

    let restored_list = env
        .rpc
        .request("task.list", json!({}), 5_000)
        .await
        .unwrap();
    assert!(
        restored_list["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"].as_str() == Some(active_tid.as_str())),
        "restored task must reappear in default task.list"
    );

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lifecycle_rpcs_require_task_submit_scope() {
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    let env = TestEnv::start(true).await;
    env.reset_markers();
    env.set_scenario("ok");

    let launched = env
        .launch(json!({
            "mode": "autonomy",
            "verifyCommands": ["./verify.sh"],
            "maxAttempts": 1
        }))
        .await
        .unwrap();
    let tid = launched["taskId"].as_str().unwrap().to_string();
    env.wait_status(&tid, &["done"], 15).await;

    let addr = env
        .handle
        .as_ref()
        .unwrap()
        .local_addr
        .lock()
        .unwrap()
        .expect("wss bound");
    let ws_url = format!("ws://{}/", addr);

    let sk = SigningKey::from_bytes(&[9u8; 32]);
    let vk = sk.verifying_key();
    let jwk = json!({
        "kty": "OKP",
        "crv": "Ed25519",
        "x": b64url(vk.as_bytes()),
    });

    let token = env
        .rpc
        .request(
            "auth.createToken",
            json!({ "principalId": "reader", "scopes": ["local:read"], "ttlMs": 600_000, "jwk": jwk }),
            5_000,
        )
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let expected_htu = format!("http://{}/", addr);
    let proof = make_dpop_jwt(&sk, &jwk, "WS", &expected_htu, "jti_lc_1");
    ws.send(WsMsg::Text(
        json!({ "id": "l1", "method": "auth.login", "params": { "token": token, "dpop": proof, "htu": expected_htu } })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let _ = recv_text(&mut ws).await;

    for (req_id, method, params) in [
        ("r_resume", "task.resume", json!({ "taskId": tid })),
        ("r_retry", "task.retry", json!({ "taskId": tid })),
        (
            "r_archive",
            "task.archive",
            json!({ "taskId": tid, "archived": true }),
        ),
    ] {
        ws.send(WsMsg::Text(
            json!({ "id": req_id, "method": method, "params": params })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let resp = recv_text(&mut ws).await;
        assert!(
            resp.contains("POLICY_DENIED"),
            "{} must require task:submit scope, got: {}",
            method,
            resp
        );
    }

    env.stop().await;
}

fn init_git_repo_sync(repo: &Path) {
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test User"][..],
        &["add", "."][..],
        &["commit", "-m", "init"][..],
    ] {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .status()
            .expect("run git");
        assert!(status.success(), "git {:?} failed", args);
    }
}

#[tokio::test]
async fn worktree_metadata_persistence_dirty_protection_cleanup_inventory_and_prune() {
    let env = TestEnv::start(false).await;
    init_git_repo_sync(&env.repo);

    // 1. Launch single-repo task with isolationMode = "auto" -> creates worktree & persists metadata
    let launched = env
        .launch(json!({
            "mode": "autonomy",
            "isolationMode": "auto",
            "verifyCommands": ["./verify.sh"],
            "autoStart": true,
        }))
        .await
        .expect("launch worktree task");
    let tid = launched["taskId"].as_str().unwrap().to_string();
    let mission = env.wait_status(&tid, &["done"], 20).await;
    let task = &mission["task"];
    assert_eq!(task["workspaceMode"].as_str(), Some("worktree"));
    let wt_path_str = task["worktreePath"]
        .as_str()
        .expect("worktreePath must be persisted on TaskRecord")
        .to_string();
    let wt_repo_root = task["worktreeRepoRoot"]
        .as_str()
        .expect("worktreeRepoRoot must be persisted on TaskRecord")
        .to_string();
    assert_eq!(
        std::fs::canonicalize(&wt_repo_root).unwrap(),
        std::fs::canonicalize(&env.repo).unwrap()
    );
    let wt_path = PathBuf::from(&wt_path_str);
    assert!(wt_path.exists(), "worktree dir must exist on disk");

    // 2. Fake omp wrote result.txt + .fake-calls -> worktree is dirty
    let res = env
        .rpc
        .request("workstation.resources", json!({}), 10_000)
        .await
        .expect("workstation.resources");
    let wts = res["worktrees"]
        .as_array()
        .expect("worktrees array in resources");
    let entry = wts
        .iter()
        .find(|w| w["taskId"].as_str() == Some(tid.as_str()))
        .expect("task worktree must appear in workstation.resources");
    assert_eq!(entry["clean"].as_bool(), Some(false));
    assert_eq!(entry["orphan"].as_bool(), Some(false));
    assert!(entry["dirtyCount"].as_i64().unwrap_or(0) >= 1);

    // 3. Archiving dirty worktree without force must fail with WORKTREE_DIRTY and leave task unarchived
    let dirty_err = env
        .rpc
        .request(
            "task.archive",
            json!({ "taskId": tid, "archived": true }),
            10_000,
        )
        .await
        .expect_err("archiving dirty worktree without force must fail");
    assert_eq!(dirty_err.code, "WORKTREE_DIRTY");
    assert!(wt_path.exists(), "dirty worktree must not be deleted");

    // 4. Archiving with keepWorktree: true succeeds while keeping worktree on disk
    let keep_resp = env
        .rpc
        .request(
            "task.archive",
            json!({ "taskId": tid, "archived": true, "keepWorktree": true }),
            10_000,
        )
        .await
        .expect("archive with keepWorktree must succeed");
    assert_eq!(keep_resp["archived"].as_bool(), Some(true));
    assert!(wt_path.exists(), "keepWorktree must preserve worktree");

    // Restore, clean worktree, then archive -> removes worktree & clears worktreePath
    env.rpc
        .request(
            "task.archive",
            json!({ "taskId": tid, "archived": false }),
            10_000,
        )
        .await
        .expect("restore task");
    for args in [&["reset", "--hard", "HEAD"][..], &["clean", "-fd"][..]] {
        let st = std::process::Command::new("git")
            .args(args)
            .current_dir(&wt_path)
            .status()
            .unwrap();
        assert!(st.success());
    }
    let clean_archive = env
        .rpc
        .request(
            "task.archive",
            json!({ "taskId": tid, "archived": true }),
            10_000,
        )
        .await
        .expect("clean archive must remove worktree");
    assert_eq!(
        clean_archive["worktreeCleanup"]["removed"].as_bool(),
        Some(true)
    );
    assert!(
        clean_archive["task"]["worktreePath"].is_null(),
        "worktreePath must be cleared after removal"
    );
    assert!(
        !wt_path.exists(),
        "clean worktree must be removed on archive"
    );

    // 5. Launch a second worktree task, test task.delete WORKTREE_DIRTY protection and force: true
    let launched2 = env
        .launch(json!({
            "mode": "autonomy",
            "isolationMode": "worktree",
            "verifyCommands": ["./verify.sh"],
            "autoStart": true,
        }))
        .await
        .expect("launch second worktree task");
    let tid2 = launched2["taskId"].as_str().unwrap().to_string();
    let mission2 = env.wait_status(&tid2, &["done"], 20).await;
    let wt_path2 = PathBuf::from(mission2["task"]["worktreePath"].as_str().unwrap());
    assert!(wt_path2.exists());

    let del_err = env
        .rpc
        .request("task.delete", json!({ "taskId": tid2 }), 10_000)
        .await
        .expect_err("deleting dirty worktree without force must fail");
    assert_eq!(del_err.code, "WORKTREE_DIRTY");
    assert!(wt_path2.exists());

    let del_force = env
        .rpc
        .request(
            "task.delete",
            json!({ "taskId": tid2, "force": true }),
            10_000,
        )
        .await
        .expect("forced delete must succeed");
    assert_eq!(del_force["deleted"].as_bool(), Some(true));
    assert_eq!(
        del_force["worktreeCleanup"]["removed"].as_bool(),
        Some(true)
    );
    assert!(!wt_path2.exists(), "forced delete must remove worktree");

    // 6. Create an orphan worktree under <home>/worktrees/orphan_wt and verify inventory, remove, and prune
    let home = env._tmp.path().join("home");
    let orphan_wt = home.join("worktrees").join("orphan_wt");
    workstation_server::gitops::create_worktree(&env.repo, &orphan_wt)
        .await
        .expect("create orphan worktree");

    let res2 = env
        .rpc
        .request("workstation.resources", json!({}), 10_000)
        .await
        .expect("workstation.resources with orphan");
    let orphan_entry = res2["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["path"].as_str() == Some(orphan_wt.to_string_lossy().as_ref()))
        .expect("orphan worktree must appear in resources inventory");
    assert_eq!(orphan_entry["orphan"].as_bool(), Some(true));
    assert_eq!(orphan_entry["clean"].as_bool(), Some(true));

    let rm_resp = env
        .rpc
        .request(
            "worktree.remove",
            json!({ "path": orphan_wt.to_string_lossy() }),
            10_000,
        )
        .await
        .expect("worktree.remove on clean orphan must succeed");
    assert_eq!(rm_resp["removed"].as_bool(), Some(true));
    assert!(!orphan_wt.exists());

    let prune_resp = env
        .rpc
        .request("worktree.prune", json!({}), 10_000)
        .await
        .expect("worktree.prune must succeed");
    assert_eq!(prune_resp["ok"].as_bool(), Some(true));

    env.stop().await;
}
