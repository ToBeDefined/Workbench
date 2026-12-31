use ed25519_dalek::{Signer, SigningKey};
use futures::SinkExt;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::{ServerHandle, start_server};
use workstation_server::{ServerConfig, types::*, verify};

const FAKE_OMP_PY: &str = r#"#!/usr/bin/env python3
import sys, json, os, threading

args = sys.argv[1:]
cwd = "."
if "--cwd" in args:
    cwd = args[args.index("--cwd") + 1]
cfg_p = os.path.join(cwd, ".fake-plan.json")
cfg = json.load(open(cfg_p)) if os.path.exists(cfg_p) else {"mode": "ok"}
calls_p = os.path.join(cwd, ".fake-calls")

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

send({"type": "ready", "sessionId": "fake-checkpoint-session"})

mode = cfg.get("mode", "ok")
blocked_pid = None

def finish_turn(pid, status="completed"):
    send({"type": "prompt_result", "id": pid, "status": status, "sessionSettled": True})

def write_file(name, content):
    with open(os.path.join(cwd, name), "w") as f:
        f.write(content)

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
        msg = str(m.get("message", ""))
        write_file(".last-prompt.txt", msg)
        n = inc_calls()
        if mode == "multi_turn_edits":
            if n == 1:
                write_file("result.txt", "21\n")
                rm = os.path.join(cwd, "removable.txt")
                if os.path.exists(rm):
                    os.remove(rm)
                write_file("extra_turn1.txt", "created in turn 1\n")
                txt = "turn 1 made partial edits"
            else:
                write_file("result.txt", "42\n")
                write_file("extra_turn2.txt", "created in turn 2\n")
                txt = "turn 2 completed result=42"
            send({"type": "agent_start"})
            send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": txt}]}})
            finish_turn(pid)
        elif mode == "block_on_turn2":
            if n == 1:
                write_file("result.txt", "21\n")
                write_file("turn1_file.txt", "t1\n")
                send({"type": "agent_start"})
                send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "turn 1 done"}]}})
                finish_turn(pid)
            elif n == 2:
                write_file("result.txt", "99\n")
                write_file("turn2_in_flight.txt", "running\n")
                write_file(".turn2-started", "yes\n")
                blocked_pid = pid
                send({"type": "agent_start"})
                # Wait for abort RPC from server
            else:
                write_file("result.txt", "42\n")
                send({"type": "agent_start"})
                send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "post-rewind turn succeeded"}]}})
                finish_turn(pid)
        elif mode == "stagnate_3":
            write_file("result.txt", f"{n}\n")
            send({"type": "agent_start"})
            send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": f"attempt {n}"}]}})
            finish_turn(pid)
        else:
            write_file("result.txt", "42\n")
            send({"type": "agent_start"})
            send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "ok"}]}})
            finish_turn(pid)
"#;

struct TestEnv {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
    non_git_dir: PathBuf,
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
        std::fs::write(&fake_omp, FAKE_OMP_PY).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake_omp, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        run_git(&repo, &["init", "-q"]);
        run_git(&repo, &["config", "user.email", "test@example.com"]);
        run_git(&repo, &["config", "user.name", "Tester"]);
        write_verify_sh(&repo);
        std::fs::write(
            repo.join(".gitignore"),
            "*.log\n.fake-*\n.last-prompt.txt\n.turn2-started\n",
        )
        .unwrap();
        std::fs::write(repo.join("result.txt"), "0\n").unwrap();
        std::fs::write(repo.join("removable.txt"), "keep me\n").unwrap();
        run_git(&repo, &["add", "."]);
        run_git(&repo, &["commit", "-qm", "init"]);

        let non_git_dir = tmp.path().join("plain_dir");
        std::fs::create_dir_all(&non_git_dir).unwrap();
        std::fs::write(non_git_dir.join("result.txt"), "0\n").unwrap();
        write_verify_sh(&non_git_dir);

        let cfg = ServerConfig {
            home: home.clone(),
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
            home,
            repo,
            non_git_dir,
            handle: Some(handle),
            rpc,
        }
    }

    fn set_scenario(&self, dir: &Path, v: Value) {
        std::fs::write(
            dir.join(".fake-plan.json"),
            serde_json::to_string_pretty(&v).unwrap(),
        )
        .unwrap();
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
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        let m = self
            .rpc
            .request("workstation.mission", json!({ "taskId": task_id }), 5_000)
            .await
            .unwrap();
        panic!(
            "timed out waiting for status {:?} on task {}: {}",
            targets,
            task_id,
            serde_json::to_string_pretty(&m).unwrap()
        );
    }

    async fn stop(mut self) {
        if let Some(h) = self.handle.take() {
            h.shutdown().await;
        }
    }
}

fn run_git(cwd: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn write_verify_sh(dir: &Path) {
    let p = dir.join("verify.sh");
    std::fs::write(
        &p,
        "#!/bin/sh\nif [ \"$(cat result.txt)\" = \"42\" ]; then exit 0; else echo 'expected 42'; exit 1; fi\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn make_dpop_jwt(sk: &SigningKey, jwk: &Value, method: &str, htu: &str, jti: &str) -> String {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let hdr =
        serde_json::to_string(&json!({ "alg": "EdDSA", "typ": "dpop+jwt", "jwk": jwk })).unwrap();
    let pay = serde_json::to_string(&json!({
        "htm": method,
        "htu": htu,
        "iat": now_ms() / 1000,
        "jti": jti
    }))
    .unwrap();
    let signing = format!(
        "{}.{}",
        b64.encode(hdr.as_bytes()),
        b64.encode(pay.as_bytes())
    );
    let sig = sk.sign(signing.as_bytes());
    format!("{}.{}", signing, b64.encode(sig.to_bytes()))
}

async fn recv_text(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> String {
    use futures::StreamExt;
    for _ in 0..20 {
        let res = tokio::time::timeout(Duration::from_secs(3), ws.next()).await;
        if let Ok(Some(Ok(m))) = res {
            if let tokio_tungstenite::tungstenite::Message::Text(t) = m {
                return t.to_string();
            }
        } else {
            return String::new();
        }
    }
    String::new()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn multi_turn_checkpoints_and_rewind_restores_workspace_and_resets_failure_state() {
    let env = TestEnv::start(false).await;
    env.set_scenario(&env.repo, json!({ "mode": "multi_turn_edits" }));

    // Add an ignored log file that must survive rewind, and record HEAD before launch
    std::fs::write(env.repo.join("ignored.log"), "keep ignored\n").unwrap();
    let head_before = run_git(&env.repo, &["rev-parse", "HEAD"]);
    let tree_before_turn1 = verify::tree_hash_of(&env.repo).await.0;

    let launched = env
        .launch(json!({ "verifyCommands": ["./verify.sh"] }))
        .await
        .unwrap();
    let tid = launched["taskId"].as_str().unwrap().to_string();

    let mission = env.wait_status(&tid, &["done"], 30).await;
    assert_eq!(mission["isGitRepo"].as_bool(), Some(true));

    // Verify 2 checkpoints were created (before turn 1 and before turn 2)
    let cps_rpc = env
        .rpc
        .request("task.checkpoints", json!({ "taskId": tid }), 5_000)
        .await
        .unwrap();
    let cps = cps_rpc["checkpoints"].as_array().unwrap();
    assert_eq!(
        cps.len(),
        2,
        "expected 2 checkpoints for 2 turns: {:?}",
        cps
    );
    assert_eq!(
        mission["checkpoints"].as_array().unwrap().len(),
        2,
        "build_mission must include recent checkpoints"
    );

    // Checkpoints are returned newest-first; attempt 1 is the earliest
    let cp1 = cps
        .iter()
        .find(|c| c["attempt"].as_i64() == Some(1))
        .expect("checkpoint for attempt 1");
    let cp2 = cps
        .iter()
        .find(|c| c["attempt"].as_i64() == Some(2))
        .expect("checkpoint for attempt 2");

    assert_eq!(cp1["treeHash"].as_str().unwrap(), tree_before_turn1);
    assert!(
        cp1["refName"]
            .as_str()
            .unwrap()
            .starts_with(&format!("refs/workbench/checkpoints/{}/", tid))
    );

    // Verify Git refs exist and HEAD is completely untouched
    let refs = run_git(
        &env.repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/workbench/checkpoints/{}/", tid),
        ],
    );
    let ref_lines: Vec<&str> = refs.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(ref_lines.len(), 2, "both checkpoint refs must be pinned");
    assert_eq!(run_git(&env.repo, &["rev-parse", "HEAD"]), head_before);

    // Verify no temporary index files were left inside the task worktree
    for entry in std::fs::read_dir(&env.repo).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().to_string();
        assert!(
            !name.contains(".idx"),
            "temp index must never be in worktree: {}",
            name
        );
    }

    // Rewind to checkpoint 1 (pre-turn-1 state)
    let cp1_id = cp1["id"].as_str().unwrap().to_string();
    let rw = env
        .rpc
        .request(
            "task.rewind",
            json!({ "taskId": tid, "checkpointId": cp1_id }),
            10_000,
        )
        .await
        .unwrap();
    assert_eq!(rw["ok"].as_bool(), Some(true));
    assert_eq!(rw["checkpoint"]["id"].as_str(), Some(cp1_id.as_str()));
    assert_eq!(rw["treeHash"].as_str(), Some(tree_before_turn1.as_str()));

    // Verify workspace files were restored byte-for-byte
    assert_eq!(
        std::fs::read_to_string(env.repo.join("result.txt")).unwrap(),
        "0\n"
    );
    assert_eq!(
        std::fs::read_to_string(env.repo.join("removable.txt")).unwrap(),
        "keep me\n"
    );
    assert!(!env.repo.join("extra_turn1.txt").exists());
    assert!(!env.repo.join("extra_turn2.txt").exists());
    assert_eq!(
        std::fs::read_to_string(env.repo.join("ignored.log")).unwrap(),
        "keep ignored\n",
        "ignored files must survive rewind"
    );
    assert_eq!(verify::tree_hash_of(&env.repo).await.0, tree_before_turn1);
    assert_eq!(run_git(&env.repo, &["rev-parse", "HEAD"]), head_before);

    // Verify workspace_rewound event and reset of repeat_fail_count & failure_sig
    let events_res = env
        .rpc
        .request(
            "context.events",
            json!({ "taskId": tid, "afterSeq": 0, "limit": 200 }),
            5_000,
        )
        .await
        .unwrap();
    let events = events_res["events"].as_array().unwrap();
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "workspace_rewound" && e["payload"]["checkpointId"] == cp1_id),
        "must emit workspace_rewound event"
    );
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "checkpoint_created" && e["payload"]["id"] == cp2["id"]),
        "must emit checkpoint_created events"
    );

    let store = &env.handle.as_ref().unwrap().state.store;
    let task_after = store.get_task(&tid).await.unwrap().unwrap();
    assert_eq!(task_after.repeat_fail_count, 0);
    assert_eq!(task_after.failure_sig, "");

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rewind_while_turn_in_flight_interrupts_cleanly_and_preserves_conversation() {
    let env = TestEnv::start(false).await;
    env.set_scenario(&env.repo, json!({ "mode": "block_on_turn2" }));

    let launched = env
        .launch(json!({ "verifyCommands": ["./verify.sh"] }))
        .await
        .unwrap();
    let tid = launched["taskId"].as_str().unwrap().to_string();

    // Wait until turn 2 has started and is actively blocked in-flight
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        if env.repo.join(".turn2-started").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        env.repo.join(".turn2-started").exists(),
        "turn 2 must be actively in flight"
    );

    let cps_rpc = env
        .rpc
        .request("task.checkpoints", json!({ "taskId": tid }), 5_000)
        .await
        .unwrap();
    let cps = cps_rpc["checkpoints"].as_array().unwrap();
    let cp1 = cps
        .iter()
        .find(|c| c["attempt"].as_i64() == Some(1))
        .expect("checkpoint 1 must exist while turn 2 is running");
    let cp1_id = cp1["id"].as_str().unwrap().to_string();

    // Rewind while turn 2 is actively running
    let rw = env
        .rpc
        .request(
            "task.rewind",
            json!({ "taskId": tid, "checkpointId": cp1_id }),
            15_000,
        )
        .await
        .unwrap();
    assert_eq!(rw["ok"].as_bool(), Some(true));
    assert_eq!(
        std::fs::read_to_string(env.repo.join("result.txt")).unwrap(),
        "0\n"
    );
    assert!(!env.repo.join("turn1_file.txt").exists());
    assert!(!env.repo.join("turn2_in_flight.txt").exists());

    // Submit follow-up steering prompt after rewind: existing session/conversation stays alive
    let sub = env
        .rpc
        .request(
            "prompt.submit",
            json!({ "taskId": tid, "text": "now write 42 cleanly" }),
            10_000,
        )
        .await
        .unwrap();
    assert!(
        sub["status"].as_str().is_some(),
        "follow-up prompt.submit must succeed: {:?}",
        sub
    );

    env.wait_status(&tid, &["done"], 20).await;
    assert_eq!(
        std::fs::read_to_string(env.repo.join("result.txt")).unwrap(),
        "42\n"
    );

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rewind_guardrails_cross_task_non_git_and_scopes() {
    use base64::Engine;
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    let env = TestEnv::start(true).await;
    env.set_scenario(&env.repo, json!({ "mode": "ok" }));
    env.set_scenario(&env.non_git_dir, json!({ "mode": "ok" }));

    // Launch Task A in Git repo
    let la = env
        .launch(json!({ "verifyCommands": ["./verify.sh"] }))
        .await
        .unwrap();
    let tid_a = la["taskId"].as_str().unwrap().to_string();
    env.wait_status(&tid_a, &["done"], 20).await;
    let cps_a = env
        .rpc
        .request("task.checkpoints", json!({ "taskId": tid_a }), 5_000)
        .await
        .unwrap();
    let cp_a_id = cps_a["checkpoints"][0]["id"].as_str().unwrap().to_string();

    // Launch Task B in Git repo
    let lb = env
        .launch(json!({ "goal": "second task", "verifyCommands": ["./verify.sh"] }))
        .await
        .unwrap();
    let tid_b = lb["taskId"].as_str().unwrap().to_string();
    env.wait_status(&tid_b, &["done"], 20).await;

    // 1. Cross-task checkpoint mismatch must be rejected
    let cross_err = env
        .rpc
        .request(
            "task.rewind",
            json!({ "taskId": tid_b, "checkpointId": cp_a_id }),
            5_000,
        )
        .await;
    assert!(
        cross_err.is_err(),
        "task.rewind must reject checkpointId belonging to another task"
    );

    // 2. Non-Git workspace: isGitRepo=false, 0 checkpoints, rewind rejected
    let ln = env
        .launch(json!({
            "goal": "non-git task",
            "cwd": env.non_git_dir.to_string_lossy(),
            "verifyCommands": ["./verify.sh"]
        }))
        .await
        .unwrap();
    let tid_ng = ln["taskId"].as_str().unwrap().to_string();
    let m_ng = env.wait_status(&tid_ng, &["done"], 20).await;
    assert_eq!(m_ng["isGitRepo"].as_bool(), Some(false));
    assert!(m_ng["checkpoints"].as_array().unwrap().is_empty());
    let ng_err = env
        .rpc
        .request(
            "task.rewind",
            json!({ "taskId": tid_ng, "checkpointId": cp_a_id }),
            5_000,
        )
        .await;
    assert!(ng_err.is_err(), "task.rewind must reject non-Git workspace");

    // 3. Scope enforcement over remote WS:
    //    task.checkpoints requires local:read; task.rewind requires task:submit
    let addr = env
        .handle
        .as_ref()
        .unwrap()
        .local_addr
        .lock()
        .unwrap()
        .unwrap();
    let ws_url = format!("ws://{}", addr);
    let sk = SigningKey::from_bytes(&[7u8; 32]);
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let jwk = json!({
        "kty": "OKP",
        "crv": "Ed25519",
        "x": b64.encode(sk.verifying_key().to_bytes())
    });

    // Token with only gate:resolve (no local:read / task:submit) -> denied both task.checkpoints and task.rewind
    let t_read_only = env
        .rpc
        .request(
            "auth.createToken",
            json!({ "principalId": "no-read", "scopes": ["gate:resolve"], "ttlMs": 600_000, "jwk": jwk }),
            5_000,
        )
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    {
        let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        let expected_htu = format!("http://{}/", addr);
        let proof = make_dpop_jwt(&sk, &jwk, "WS", &expected_htu, "jti_cp_1");
        ws.send(WsMsg::Text(
            json!({ "id": "l1", "method": "auth.login", "params": { "token": t_read_only, "dpop": proof, "htu": expected_htu } })
                .to_string().into(),
        ))
        .await
        .unwrap();
        let _ = recv_text(&mut ws).await;

        ws.send(WsMsg::Text(
            json!({ "id": "c1", "method": "task.checkpoints", "params": { "taskId": tid_a } })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let r1 = recv_text(&mut ws).await;
        assert!(
            r1.contains("POLICY_DENIED"),
            "task.checkpoints must require local:read, got: {}",
            r1
        );

        ws.send(WsMsg::Text(
            json!({ "id": "r1", "method": "task.rewind", "params": { "taskId": tid_a, "checkpointId": cp_a_id } })
                .to_string().into(),
        ))
        .await
        .unwrap();
        let r2 = recv_text(&mut ws).await;
        assert!(
            r2.contains("POLICY_DENIED"),
            "task.rewind must require task:submit, got: {}",
            r2
        );
    }

    // Token with local:read -> allowed task.checkpoints, still denied task.rewind
    let t_local_read = env
        .rpc
        .request(
            "auth.createToken",
            json!({ "principalId": "lr", "scopes": ["local:read"], "ttlMs": 600_000, "jwk": jwk }),
            5_000,
        )
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    {
        let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        let expected_htu = format!("http://{}/", addr);
        let proof = make_dpop_jwt(&sk, &jwk, "WS", &expected_htu, "jti_cp_2");
        ws.send(WsMsg::Text(
            json!({ "id": "l2", "method": "auth.login", "params": { "token": t_local_read, "dpop": proof, "htu": expected_htu } })
                .to_string().into(),
        ))
        .await
        .unwrap();
        let _ = recv_text(&mut ws).await;

        ws.send(WsMsg::Text(
            json!({ "id": "c2", "method": "task.checkpoints", "params": { "taskId": tid_a } })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let r1 = recv_text(&mut ws).await;
        assert!(
            r1.contains("\"checkpoints\""),
            "local:read must allow task.checkpoints, got: {}",
            r1
        );

        ws.send(WsMsg::Text(
            json!({ "id": "r2", "method": "task.rewind", "params": { "taskId": tid_a, "checkpointId": cp_a_id } })
                .to_string().into(),
        ))
        .await
        .unwrap();
        let r2 = recv_text(&mut ws).await;
        assert!(
            r2.contains("POLICY_DENIED"),
            "local:read without task:submit must deny task.rewind, got: {}",
            r2
        );
    }

    env.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn checkpoint_retention_pruning_and_task_archive_cleanup() {
    let env = TestEnv::start(false).await;
    env.handle
        .as_ref()
        .unwrap()
        .state
        .supervisor
        .set_checkpoint_retention_limit(2);
    env.set_scenario(&env.repo, json!({ "mode": "stagnate_3" }));

    let launched = env
        .launch(json!({
            "verifyCommands": ["./verify.sh"],
            "maxAttempts": 3
        }))
        .await
        .unwrap();
    let tid = launched["taskId"].as_str().unwrap().to_string();

    // Wait for stagnation / exhaustion failure after 3 attempts
    env.wait_status(&tid, &["stagnated", "failed", "waiting_gate"], 30)
        .await;

    let cps_rpc = env
        .rpc
        .request("task.checkpoints", json!({ "taskId": tid }), 5_000)
        .await
        .unwrap();
    let cps = cps_rpc["checkpoints"].as_array().unwrap();
    assert_eq!(
        cps.len(),
        2,
        "retention limit of 2 must prune oldest checkpoint: {:?}",
        cps
    );

    let refs = run_git(
        &env.repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/workbench/checkpoints/{}/", tid),
        ],
    );
    let ref_lines: Vec<&str> = refs.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(
        ref_lines.len(),
        2,
        "retention limit of 2 must prune oldest Git ref: {:?}",
        ref_lines
    );

    // Archive task and verify all refs, DB checkpoints, and temp index dir are cleaned up
    let arch = env
        .rpc
        .request("task.archive", json!({ "taskId": tid }), 10_000)
        .await
        .unwrap();
    assert_eq!(arch["status"].as_str(), Some("archived"));

    let cps_after = env
        .rpc
        .request("task.checkpoints", json!({ "taskId": tid }), 5_000)
        .await
        .unwrap();
    assert!(
        cps_after["checkpoints"].as_array().unwrap().is_empty(),
        "archived task must have 0 checkpoints"
    );

    let refs_after = run_git(
        &env.repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/workbench/checkpoints/{}/", tid),
        ],
    );
    assert!(
        refs_after.trim().is_empty(),
        "archived task must prune all checkpoint Git refs, got: {}",
        refs_after
    );
    assert!(
        !env.home.join("checkpoints").join(&tid).exists(),
        "archived task must remove temp checkpoint dir"
    );

    env.stop().await;
}
