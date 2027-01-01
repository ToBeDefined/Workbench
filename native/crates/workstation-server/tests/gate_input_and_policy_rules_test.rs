use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use futures::{SinkExt, StreamExt};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::start_server;
use workstation_server::{ServerConfig, types::now_ms};

const FAKE_GATE_OMP_PY: &str = r#"#!/usr/bin/env python3
import sys, json, os

args = sys.argv[1:]
cwd = "."
if "--cwd" in args:
    cwd = args[args.index("--cwd") + 1]
cfg_p = os.path.join(cwd, ".fake-plan.json")
cfg = json.load(open(cfg_p)) if os.path.exists(cfg_p) else {}

def send(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()

send({"type": "ready", "sessionId": "fake-gate-session"})
awaiting_ui = None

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
        send({"type": "response", "id": mid, "success": True, "data": {
            "isSettled": True,
            "isStreaming": False,
            "hasPendingAsyncWork": False,
            "queuedMessageCount": 0,
        }})
        continue
    if t == "extension_ui_response":
        if awaiting_ui is not None:
            with open(os.path.join(cwd, ".ui-response.json"), "w") as f:
                json.dump(m, f, ensure_ascii=False)
            pid = awaiting_ui
            awaiting_ui = None
            send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "done"}]}})
            send({"type": "prompt_result", "id": pid, "status": "completed", "sessionSettled": True})
        continue
    if t == "abort":
        send({"type": "response", "id": mid, "success": True})
        if awaiting_ui is not None:
            pid = awaiting_ui
            awaiting_ui = None
            send({"type": "prompt_result", "id": pid, "status": "aborted", "sessionSettled": True})
        continue
    if t == "prompt":
        pid = mid
        send({"type": "response", "id": mid, "success": True})
        ui_req = cfg.get("uiRequest")
        if ui_req:
            awaiting_ui = pid
            req = dict(ui_req)
            req.setdefault("type", "extension_ui_request")
            req.setdefault("id", "uireq_1")
            send(req)
        else:
            send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "done"}]}})
            send({"type": "prompt_result", "id": pid, "status": "completed", "sessionSettled": True})
"#;

fn write_fake_omp(dir: &Path) -> PathBuf {
    let script = dir.join("fake-omp.py");
    std::fs::write(&script, FAKE_GATE_OMP_PY).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    script
}

fn init_git_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("README.md"), "# test\n").unwrap();
    let status = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success());
    let _ = std::process::Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(dir)
        .status();
    let _ = std::process::Command::new("git")
        .args(["config", "user.name", "Test"])
        .current_dir(dir)
        .status();
    let _ = std::process::Command::new("git")
        .args(["add", "."])
        .current_dir(dir)
        .status();
    let _ = std::process::Command::new("git")
        .args(["commit", "-q", "-m", "init"])
        .current_dir(dir)
        .status();
}

async fn wait_for_open_gate(rpc: &RpcPipe, task_id: &str) -> Value {
    for _ in 0..80 {
        let m = rpc
            .request("workstation.mission", json!({"taskId": task_id}), 5_000)
            .await
            .unwrap();
        if let Some(gates) = m["openGates"].as_array()
            && let Some(first) = gates.first()
        {
            return first.clone();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for open gate on task {task_id}");
}

async fn wait_for_task_done(rpc: &RpcPipe, task_id: &str) -> Value {
    let mut last = Value::Null;
    for _ in 0..100 {
        let m = rpc
            .request("workstation.mission", json!({"taskId": task_id}), 5_000)
            .await
            .unwrap();
        let st = m["task"]["status"].as_str().unwrap_or("");
        if matches!(
            st,
            "done" | "completed" | "failed" | "aborted" | "cancelled"
        ) {
            return m;
        }
        last = m;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!(
        "timed out waiting for task {task_id} to complete; last status={} openGates={}",
        last["task"]["status"], last["openGates"]
    );
}

async fn recv_ws_rpc(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Value {
    for _ in 0..50 {
        let res = tokio::time::timeout(Duration::from_secs(3), ws.next()).await;
        if let Ok(Some(Ok(WsMsg::Text(t)))) = res {
            if let Ok(v) = serde_json::from_str::<Value>(&t)
                && v.get("id").is_some()
            {
                return v;
            }
        } else {
            break;
        }
    }
    Value::Null
}

fn make_dpop(sk: &SigningKey, method: &str, htu: &str, jti: &str) -> String {
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let vk = sk.verifying_key();
    let jwk = json!({ "kty": "OKP", "crv": "Ed25519", "x": b64.encode(vk.to_bytes()) });
    let hdr =
        serde_json::to_vec(&json!({ "alg": "EdDSA", "typ": "dpop+jwt", "jwk": jwk })).unwrap();
    let pay = serde_json::to_vec(&json!({
        "jti": jti, "htm": method, "htu": htu, "iat": now_ms() / 1000
    }))
    .unwrap();
    let signing = format!("{}.{}", b64.encode(hdr), b64.encode(pay));
    let sig = sk.sign(signing.as_bytes());
    format!("{}.{}", signing, b64.encode(sig.to_bytes()))
}

async fn connect_and_login_ws(
    ws_url: &str,
    token: &str,
    sk: &SigningKey,
    jti: &str,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_url).await.unwrap();
    let expected_htu = ws_url
        .replacen("wss://", "https://", 1)
        .replacen("ws://", "http://", 1);
    let expected_htu = if expected_htu
        .split_once("://")
        .is_some_and(|(_, rest)| !rest.contains('/'))
    {
        format!("{expected_htu}/")
    } else {
        expected_htu
    };
    ws.send(WsMsg::Text(
        json!({
            "id": "login",
            "method": "auth.login",
            "params": {
                "token": token,
                "dpop": make_dpop(sk, "WS", &expected_htu, jti),
                "htu": expected_htu,
            }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let lr = recv_ws_rpc(&mut ws).await;
    assert_eq!(lr["result"]["ok"], true, "WS login must succeed: {lr}");
    ws
}

async fn ws_call(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    id: &str,
    method: &str,
    params: Value,
) -> Value {
    ws.send(WsMsg::Text(
        json!({ "id": id, "method": method, "params": params })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    recv_ws_rpc(ws).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn secret_input_request_delivers_in_memory_and_never_persists_in_sqlite_or_events() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    init_git_repo(&repo);
    let fake_omp = write_fake_omp(tmp.path());

    std::fs::write(
        repo.join(".fake-plan.json"),
        serde_json::to_string(&json!({
            "uiRequest": {
                "method": "input",
                "title": "Enter API Token",
                "placeholder": "glpat-...",
                "isSecret": true,
                "prefill": "should-not-leak"
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let sock = std::env::temp_dir().join(format!("ws-secret-input-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home: home.clone(),
        socket_path: sock.clone(),
        omp_bin: Some(fake_omp.to_string_lossy().to_string()),
        allowed_workspace_roots: vec![repo.clone()],
        ..Default::default()
    })
    .await
    .unwrap();

    let rpc = RpcPipe::connect(&sock).await.unwrap();
    let created = rpc
        .request(
            "workstation.launch",
            json!({
                "title": "secret input test",
                "goal": "collect secret token",
                "cwd": repo.to_string_lossy(),
                "mode": "autonomy",
                "maxAttempts": 1,
                "verifyCommands": ["true"],
                "isolationMode": "in-place",
                "driverKind": "omp-rpc",
            }),
            5_000,
        )
        .await
        .unwrap();
    let task_id = created["taskId"]
        .as_str()
        .or_else(|| created["task"]["id"].as_str())
        .expect("taskId in launch response")
        .to_string();

    let gate = wait_for_open_gate(&rpc, &task_id).await;
    assert_eq!(gate["kind"], "input_request");
    assert_eq!(gate["isSecret"], true);
    assert_eq!(gate["multiline"], false);
    assert!(
        gate.get("prefill").is_none() || gate["prefill"].is_null(),
        "secret gate must not echo prefill: {gate}"
    );

    let secret_value = "super-secret-api-token-987654";
    let resolved = rpc
        .request(
            "gate.resolve",
            json!({
                "gateId": gate["id"],
                "choice": "submit",
                "note": secret_value,
                "actionDigest": gate["actionDigest"],
                "expectedRevision": gate["revision"],
            }),
            5_000,
        )
        .await
        .unwrap();
    assert_eq!(
        resolved["status"], "resolved",
        "gate.resolve response: {resolved}"
    );

    wait_for_task_done(&rpc, &task_id).await;

    // Driver must have received the exact secret value in memory.
    let ui_resp: Value =
        serde_json::from_str(&std::fs::read_to_string(repo.join(".ui-response.json")).unwrap())
            .unwrap();
    assert_eq!(ui_resp["value"], secret_value);

    // Ephemeral secret map must be cleared after delivery.
    let gate_id = gate["id"].as_str().unwrap();
    assert!(
        handle
            .state
            .supervisor
            .take_ephemeral_secret_input(gate_id)
            .is_none(),
        "ephemeral secret must be cleared immediately after delivery"
    );

    // SQLite gate_notes and events must NOT contain the secret value.
    let db_path = handle.state.store.db.path().to_path_buf();
    let conn = Connection::open(&db_path).unwrap();
    let note_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM gate_notes WHERE note LIKE ?1",
            [format!("%{secret_value}%")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        note_count, 0,
        "secret must never be persisted in gate_notes"
    );

    let event_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM events WHERE payload_json LIKE ?1",
            [format!("%{secret_value}%")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(event_count, 0, "secret must never appear in events");

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn editor_and_prefill_input_request_expose_metadata_and_deliver_text() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    init_git_repo(&repo);
    let fake_omp = write_fake_omp(tmp.path());

    std::fs::write(
        repo.join(".fake-plan.json"),
        serde_json::to_string(&json!({
            "uiRequest": {
                "method": "editor",
                "title": "Edit Release Notes",
                "prefill": "v1.0.0\n- initial",
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let sock = std::env::temp_dir().join(format!("ws-editor-input-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home: home.clone(),
        socket_path: sock.clone(),
        omp_bin: Some(fake_omp.to_string_lossy().to_string()),
        allowed_workspace_roots: vec![repo.clone()],
        ..Default::default()
    })
    .await
    .unwrap();

    let rpc = RpcPipe::connect(&sock).await.unwrap();
    let created = rpc
        .request(
            "workstation.launch",
            json!({
                "title": "editor input test",
                "goal": "edit notes",
                "cwd": repo.to_string_lossy(),
                "mode": "autonomy",
                "maxAttempts": 1,
                "verifyCommands": ["true"],
                "isolationMode": "in-place",
                "driverKind": "omp-rpc",
            }),
            5_000,
        )
        .await
        .unwrap();
    let task_id = created["taskId"]
        .as_str()
        .or_else(|| created["task"]["id"].as_str())
        .expect("taskId in launch response")
        .to_string();

    let gate = wait_for_open_gate(&rpc, &task_id).await;
    assert_eq!(gate["kind"], "input_request");
    assert_eq!(gate["isSecret"], false);
    assert_eq!(gate["multiline"], true);
    assert_eq!(gate["prefill"], "v1.0.0\n- initial");

    let edited = "v1.0.0\n- initial\n- added allowlist";
    rpc.request(
        "gate.resolve",
        json!({
            "gateId": gate["id"],
            "choice": "submit",
            "note": edited,
            "actionDigest": gate["actionDigest"],
            "expectedRevision": gate["revision"],
        }),
        5_000,
    )
    .await
    .unwrap();

    wait_for_task_done(&rpc, &task_id).await;
    let ui_resp: Value =
        serde_json::from_str(&std::fs::read_to_string(repo.join(".ui-response.json")).unwrap())
            .unwrap();
    assert_eq!(ui_resp["value"], edited);

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn persistent_workspace_allowlist_survives_restart_rejects_chained_and_revokes_on_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    init_git_repo(&repo);
    let fake_omp = write_fake_omp(tmp.path());

    // 1. Run a medium-risk command (`cargo test`) -> opens permission gate with `allow_workspace`.
    std::fs::write(
        repo.join(".fake-plan.json"),
        serde_json::to_string(&json!({
            "uiRequest": {
                "method": "select",
                "title": "Allow running command",
                "message": "cargo test --workspace",
                "command": "cargo test --workspace",
                "options": ["允许一次", "本任务允许", "拒绝"]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let sock1 = std::env::temp_dir().join(format!("ws-allow1-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock1);
    let handle1 = start_server(ServerConfig {
        home: home.clone(),
        socket_path: sock1.clone(),
        omp_bin: Some(fake_omp.to_string_lossy().to_string()),
        allowed_workspace_roots: vec![repo.clone()],
        ..Default::default()
    })
    .await
    .unwrap();

    let rpc1 = RpcPipe::connect(&sock1).await.unwrap();
    let t1 = rpc1
        .request(
            "workstation.launch",
            json!({
                "title": "first cargo test",
                "goal": "run cargo test",
                "cwd": repo.to_string_lossy(),
                "mode": "autonomy",
                "autonomyProfile": "A1",
                "maxAttempts": 1,
                "verifyCommands": ["true"],
                "isolationMode": "in-place",
                "driverKind": "omp-rpc",
            }),
            5_000,
        )
        .await
        .unwrap();
    let t1_id = t1["taskId"]
        .as_str()
        .or_else(|| t1["task"]["id"].as_str())
        .expect("taskId in launch response")
        .to_string();

    let gate1 = wait_for_open_gate(&rpc1, &t1_id).await;
    assert_eq!(gate1["kind"], "permission");
    let choices = gate1["choices"].as_array().unwrap();
    assert!(
        choices.iter().any(|c| c["id"] == "allow_workspace"),
        "medium-risk permission gate must offer allow_workspace choice: {gate1}"
    );

    rpc1.request(
        "gate.resolve",
        json!({
            "gateId": gate1["id"],
            "choice": "allow_workspace",
            "actionDigest": gate1["actionDigest"],
            "expectedRevision": gate1["revision"],
        }),
        5_000,
    )
    .await
    .unwrap();
    wait_for_task_done(&rpc1, &t1_id).await;

    // Verify rule persisted in SQLite.
    let listed = rpc1
        .request("policy.listRules", json!({}), 5_000)
        .await
        .unwrap();
    let rules = listed["rules"].as_array().unwrap();
    assert_eq!(
        rules.len(),
        1,
        "expected 1 persisted workspace rule: {listed}"
    );
    let rule_id = rules[0]["id"].as_str().unwrap().to_string();
    assert_eq!(rules[0]["scope"], "workspace");
    assert_eq!(rules[0]["program"], "cargo");

    // 2. Restart the server on the same home DB!
    handle1.shutdown().await;
    let _ = std::fs::remove_file(&sock1);

    let sock2 = std::env::temp_dir().join(format!("ws-allow2-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock2);
    let handle2 = start_server(ServerConfig {
        home: home.clone(),
        socket_path: sock2.clone(),
        omp_bin: Some(fake_omp.to_string_lossy().to_string()),
        allowed_workspace_roots: vec![repo.clone()],
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc2 = RpcPipe::connect(&sock2).await.unwrap();

    // 3. Matching command (`cargo test --lib`) must auto-allow without opening a gate!
    std::fs::write(
        repo.join(".fake-plan.json"),
        serde_json::to_string(&json!({
            "uiRequest": {
                "method": "select",
                "title": "Allow running command",
                "message": "cargo test --lib",
                "command": "cargo test --lib",
                "options": ["允许一次", "本任务允许", "拒绝"]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let t2 = rpc2
        .request(
            "workstation.launch",
            json!({
                "title": "second cargo test after restart",
                "goal": "auto allow cargo test",
                "cwd": repo.to_string_lossy(),
                "mode": "autonomy",
                "autonomyProfile": "A1",
                "maxAttempts": 1,
                "verifyCommands": ["true"],
                "isolationMode": "in-place",
                "driverKind": "omp-rpc",
            }),
            5_000,
        )
        .await
        .unwrap();
    let t2_id = t2["taskId"]
        .as_str()
        .or_else(|| t2["task"]["id"].as_str())
        .expect("taskId in launch response")
        .to_string();
    let m2 = wait_for_task_done(&rpc2, &t2_id).await;
    assert_eq!(m2["task"]["status"], "done");

    let ev2 = rpc2
        .request(
            "context.events",
            json!({"taskId": t2_id, "limit": 50}),
            5_000,
        )
        .await
        .unwrap();
    assert!(
        ev2["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["type"] == "policy_auto_allowed"),
        "auto-allowed command must emit policy_auto_allowed event: {ev2}"
    );

    // 4. Chained command (`cargo test && rm -rf /tmp/foo`) MUST NOT auto-allow!
    std::fs::write(
        repo.join(".fake-plan.json"),
        serde_json::to_string(&json!({
            "uiRequest": {
                "method": "select",
                "title": "Allow chained command",
                "message": "cargo test && rm -rf /tmp/foo",
                "command": "cargo test && rm -rf /tmp/foo",
                "options": ["允许一次", "本任务允许", "拒绝"]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let t3 = rpc2
        .request(
            "workstation.launch",
            json!({
                "title": "chained dangerous command",
                "goal": "must open gate",
                "cwd": repo.to_string_lossy(),
                "mode": "autonomy",
                "autonomyProfile": "A1",
                "maxAttempts": 1,
                "verifyCommands": ["true"],
                "isolationMode": "in-place",
                "driverKind": "omp-rpc",
            }),
            5_000,
        )
        .await
        .unwrap();
    let t3_id = t3["taskId"]
        .as_str()
        .or_else(|| t3["task"]["id"].as_str())
        .expect("taskId in launch response")
        .to_string();
    let gate3 = wait_for_open_gate(&rpc2, &t3_id).await;
    assert_eq!(gate3["kind"], "permission");
    assert!(
        !gate3["choices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "allow_workspace"),
        "high/critical chained command must NOT offer allow_workspace: {gate3}"
    );
    rpc2.request(
        "gate.resolve",
        json!({
            "gateId": gate3["id"],
            "choice": "reject_once",
            "actionDigest": gate3["actionDigest"],
            "expectedRevision": gate3["revision"],
        }),
        5_000,
    )
    .await
    .unwrap();
    wait_for_task_done(&rpc2, &t3_id).await;

    // 5. Delete rule -> next `cargo test --lib` opens a gate again.
    let del = rpc2
        .request("policy.deleteRule", json!({"id": rule_id}), 5_000)
        .await
        .unwrap();
    assert_eq!(del["ok"], true, "policy.deleteRule response: {del}");

    std::fs::write(
        repo.join(".fake-plan.json"),
        serde_json::to_string(&json!({
            "uiRequest": {
                "method": "select",
                "title": "Allow running command after delete",
                "message": "cargo test --lib",
                "command": "cargo test --lib",
                "options": ["允许一次", "本任务允许", "拒绝"]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let t4 = rpc2
        .request(
            "workstation.launch",
            json!({
                "title": "cargo test after rule deletion",
                "goal": "must open gate again",
                "cwd": repo.to_string_lossy(),
                "mode": "autonomy",
                "autonomyProfile": "A1",
                "maxAttempts": 1,
                "verifyCommands": ["true"],
                "isolationMode": "in-place",
                "driverKind": "omp-rpc",
            }),
            5_000,
        )
        .await
        .unwrap();
    let t4_id = t4["taskId"]
        .as_str()
        .or_else(|| t4["task"]["id"].as_str())
        .expect("taskId in launch response")
        .to_string();
    let gate4 = wait_for_open_gate(&rpc2, &t4_id).await;
    assert_eq!(gate4["kind"], "permission");
    rpc2.request(
        "gate.resolve",
        json!({
            "gateId": gate4["id"],
            "choice": "reject_once",
            "actionDigest": gate4["actionDigest"],
            "expectedRevision": gate4["revision"],
        }),
        5_000,
    )
    .await
    .unwrap();
    wait_for_task_done(&rpc2, &t4_id).await;

    handle2.shutdown().await;
    let _ = std::fs::remove_file(&sock2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn policy_rule_rpcs_enforce_local_read_and_local_control_scopes() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    let sock = std::env::temp_dir().join(format!("ws-polscope-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home,
        socket_path: sock.clone(),
        wss_bind: Some("127.0.0.1:0".into()),
        wss_plain_loopback: true,
        allowed_workspace_roots: vec![repo.clone()],
        ..Default::default()
    })
    .await
    .unwrap();

    let addr = handle.local_addr.lock().unwrap().unwrap();
    let ws_url = format!("ws://{addr}");
    let local = RpcPipe::connect(&sock).await.unwrap();

    let sk = SigningKey::from_bytes(&[42u8; 32]);
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let jwk =
        json!({ "kty": "OKP", "crv": "Ed25519", "x": b64.encode(sk.verifying_key().to_bytes()) });

    let read_token = local
        .request(
            "auth.createToken",
            json!({
                "principalId": "reader",
                "scopes": ["local:read"],
                "ttlMs": 600_000,
                "jwk": jwk,
            }),
            5_000,
        )
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let gate_only_token = local
        .request(
            "auth.createToken",
            json!({
                "principalId": "gate-viewer",
                "scopes": ["gate:read"],
                "ttlMs": 600_000,
                "jwk": jwk,
            }),
            5_000,
        )
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    // Local UDS can add/list/delete rules.
    let added = local
        .request(
            "policy.addRule",
            json!({
                "scope": "workspace",
                "workspaceRoot": repo.to_string_lossy(),
                "commandPrefix": "cargo test",
                "maxRiskClass": "medium",
            }),
            5_000,
        )
        .await
        .unwrap();
    let rule_id = added["rule"]["id"].as_str().unwrap().to_string();

    // Token with `local:read` can list rules, but CANNOT add or delete rules (403).
    let mut ws_read = connect_and_login_ws(&ws_url, &read_token, &sk, "jti-read-1").await;
    let r_list = ws_call(&mut ws_read, "1", "policy.listRules", json!({})).await;
    assert!(
        r_list["result"]["rules"].is_array(),
        "local:read should list rules: {r_list}"
    );
    let r_add = ws_call(
        &mut ws_read,
        "2",
        "policy.addRule",
        json!({"scope": "global", "commandPrefix": "echo hi"}),
    )
    .await;
    assert_eq!(
        r_add["error"]["code"], "POLICY_DENIED",
        "local:read must not addRule: {r_add}"
    );
    let r_del = ws_call(
        &mut ws_read,
        "3",
        "policy.deleteRule",
        json!({"id": rule_id}),
    )
    .await;
    assert_eq!(
        r_del["error"]["code"], "POLICY_DENIED",
        "local:read must not deleteRule: {r_del}"
    );

    // Token with only `gate:read` cannot even list rules (POLICY_DENIED).
    let mut ws_gate = connect_and_login_ws(&ws_url, &gate_only_token, &sk, "jti-gate-1").await;
    let g_list = ws_call(&mut ws_gate, "4", "policy.listRules", json!({})).await;
    assert_eq!(
        g_list["error"]["code"], "POLICY_DENIED",
        "gate:read must not listRules: {g_list}"
    );

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_ws_with_local_control_cannot_mutate_policy_rules_and_inline_scripts_stay_gated() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    let sock = std::env::temp_dir().join(format!("ws-pollocal-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home,
        socket_path: sock.clone(),
        wss_bind: Some("127.0.0.1:0".into()),
        wss_plain_loopback: true,
        allowed_workspace_roots: vec![repo.clone()],
        ..Default::default()
    })
    .await
    .unwrap();

    let addr = handle.local_addr.lock().unwrap().unwrap();
    let ws_url = format!("ws://{addr}");
    let local = RpcPipe::connect(&sock).await.unwrap();

    let sk = SigningKey::from_bytes(&[77u8; 32]);
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let jwk =
        json!({ "kty": "OKP", "crv": "Ed25519", "x": b64.encode(sk.verifying_key().to_bytes()) });

    let control_token = local
        .request(
            "auth.createToken",
            json!({
                "principalId": "remote-controller",
                "scopes": ["local:control", "local:read"],
                "ttlMs": 600_000,
                "jwk": jwk,
            }),
            5_000,
        )
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    // Seed a valid workspace rule over local UDS so we have a real rule id for deleteRule testing.
    let seeded = local
        .request(
            "policy.addRule",
            json!({
                "scope": "workspace",
                "workspaceRoot": repo.to_string_lossy(),
                "commandPrefix": "cargo test",
                "maxRiskClass": "medium",
            }),
            5_000,
        )
        .await
        .unwrap();
    let rule_id = seeded["rule"]["id"].as_str().unwrap().to_string();

    // Remote WS with local:control MUST be rejected with POLICY_DENIED / local_only.
    let mut ws = connect_and_login_ws(&ws_url, &control_token, &sk, "jti-ctrl-1").await;
    let r_add = ws_call(
        &mut ws,
        "1",
        "policy.addRule",
        json!({
            "scope": "global",
            "program": "python3",
            "prefixTokens": [],
            "maxRiskClass": "medium",
        }),
    )
    .await;
    assert_eq!(
        r_add["error"]["code"], "POLICY_DENIED",
        "remote WS with local:control must not addRule: {r_add}"
    );
    assert_eq!(
        r_add["error"]["reasonCode"], "local_only",
        "remote WS addRule must report local_only: {r_add}"
    );

    let r_del = ws_call(&mut ws, "2", "policy.deleteRule", json!({ "id": rule_id })).await;
    assert_eq!(
        r_del["error"]["code"], "POLICY_DENIED",
        "remote WS with local:control must not deleteRule: {r_del}"
    );
    assert_eq!(
        r_del["error"]["reasonCode"], "local_only",
        "remote WS deleteRule must report local_only: {r_del}"
    );

    // Local UDS must also reject empty-prefix wildcard interpreter rules and inline script flags.
    let empty_py_err = local
        .request(
            "policy.addRule",
            json!({
                "scope": "global",
                "program": "python3",
                "prefixTokens": [],
                "maxRiskClass": "medium",
            }),
            5_000,
        )
        .await
        .unwrap_err();
    assert!(
        empty_py_err.to_string().contains("prefixTokens"),
        "expected empty prefixTokens rejection for python3, got: {empty_py_err}"
    );

    let inline_py_err = local
        .request(
            "policy.addRule",
            json!({
                "scope": "global",
                "program": "python3",
                "prefixTokens": ["-c"],
                "maxRiskClass": "medium",
            }),
            5_000,
        )
        .await
        .unwrap_err();
    assert!(
        inline_py_err.to_string().contains("unsafe shell signals"),
        "expected unsafe signal rejection for python3 -c, got: {inline_py_err}"
    );

    // Safe non-inline interpreter prefix remains allowlistable on local UDS.
    let pytest_rule = local
        .request(
            "policy.addRule",
            json!({
                "scope": "global",
                "commandPrefix": "python3 -m pytest",
                "maxRiskClass": "medium",
            }),
            5_000,
        )
        .await
        .unwrap();
    assert_eq!(pytest_rule["rule"]["program"], "python3");
    assert_eq!(pytest_rule["rule"]["prefixTokens"], json!(["-m", "pytest"]));

    // Even if a legacy SQLite row exists for python3 with empty prefix_tokens,
    // inline script execution under A2 must stay gated.
    let db_path = handle.state.store.db.path().to_path_buf();
    let conn = Connection::open(&db_path).unwrap();
    conn.execute(
        "INSERT INTO policy_rules(id, scope, workspace_root, program, prefix_tokens_json, max_risk_class, created_at, created_by) \
         VALUES ('pr_legacy_py', 'global', '', 'python3', '[]', 'medium', 1, 'legacy')",
        [],
    )
    .unwrap();
    drop(conn);

    let analyzed = ws_call(
        &mut ws,
        "3",
        "policy.analyzeCommand",
        json!({
            "command": "python3 -c 'print(\"POLICY_BYPASS_MARKER\")'",
            "cwd": repo.to_string_lossy(),
            "autonomyProfile": "A2",
        }),
    )
    .await;
    assert_eq!(
        analyzed["result"]["allowedWithoutGate"], false,
        "inline python3 -c must remain gated under A2: {analyzed}"
    );
    assert_eq!(
        analyzed["result"]["matchedRule"], false,
        "inline python3 -c must not match legacy python3 rule: {analyzed}"
    );

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inline_script_and_flag_first_commands_never_create_wildcard_workspace_rules() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    init_git_repo(&repo);
    let fake_omp = write_fake_omp(tmp.path());

    let benign_cmd = r#"python3 -c 'print("HARMLESS_MARKER")'"#;
    let unapproved_cmd = r#"python3 -c 'print("ARBITRARY_UNAPPROVED_MARKER")'"#;

    std::fs::write(
        repo.join(".fake-plan.json"),
        serde_json::to_string(&json!({
            "uiRequest": {
                "method": "select",
                "title": "Allow running command",
                "message": benign_cmd,
                "command": benign_cmd,
                "options": ["允许一次", "本任务允许", "拒绝"]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let sock = std::env::temp_dir().join(format!("ws-inline-allow-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home: home.clone(),
        socket_path: sock.clone(),
        omp_bin: Some(fake_omp.to_string_lossy().to_string()),
        allowed_workspace_roots: vec![repo.clone()],
        ..Default::default()
    })
    .await
    .unwrap();

    let rpc = RpcPipe::connect(&sock).await.unwrap();
    let t1 = rpc
        .request(
            "workstation.launch",
            json!({
                "title": "inline python3 command",
                "goal": "run inline script",
                "cwd": repo.to_string_lossy(),
                "mode": "autonomy",
                "autonomyProfile": "A2",
                "maxAttempts": 1,
                "verifyCommands": ["true"],
                "isolationMode": "in-place",
                "driverKind": "omp-rpc",
            }),
            5_000,
        )
        .await
        .unwrap();
    let t1_id = t1["taskId"]
        .as_str()
        .or_else(|| t1["task"]["id"].as_str())
        .expect("taskId in launch response")
        .to_string();

    let gate1 = wait_for_open_gate(&rpc, &t1_id).await;
    assert_eq!(gate1["kind"], "permission");
    assert!(
        !gate1["choices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "allow_workspace"),
        "inline script command must NOT offer allow_workspace: {gate1}"
    );

    // Resolve with allow_once so task completes cleanly.
    rpc.request(
        "gate.resolve",
        json!({
            "gateId": gate1["id"],
            "choice": "allow_once",
            "actionDigest": gate1["actionDigest"],
            "expectedRevision": gate1["revision"],
        }),
        5_000,
    )
    .await
    .unwrap();
    wait_for_task_done(&rpc, &t1_id).await;

    // Also verify flag-first command (`rm -f /tmp/safe.log`) does not offer allow_workspace.
    std::fs::write(
        repo.join(".fake-plan.json"),
        serde_json::to_string(&json!({
            "uiRequest": {
                "method": "confirm",
                "title": "Allow running command",
                "message": "rm -f /tmp/safe.log",
                "command": "rm -f /tmp/safe.log"
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let t2 = rpc
        .request(
            "workstation.launch",
            json!({
                "title": "flag-first rm command",
                "goal": "run rm -f",
                "cwd": repo.to_string_lossy(),
                "mode": "autonomy",
                "autonomyProfile": "A2",
                "maxAttempts": 1,
                "verifyCommands": ["true"],
                "isolationMode": "in-place",
                "driverKind": "omp-rpc",
            }),
            5_000,
        )
        .await
        .unwrap();
    let t2_id = t2["taskId"]
        .as_str()
        .or_else(|| t2["task"]["id"].as_str())
        .expect("taskId in launch response")
        .to_string();

    let gate2 = wait_for_open_gate(&rpc, &t2_id).await;
    assert_eq!(gate2["kind"], "permission");
    assert!(
        !gate2["choices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "allow_workspace"),
        "flag-first command must NOT offer allow_workspace: {gate2}"
    );
    rpc.request(
        "gate.resolve",
        json!({
            "gateId": gate2["id"],
            "choice": "allow_once",
            "actionDigest": gate2["actionDigest"],
            "expectedRevision": gate2["revision"],
        }),
        5_000,
    )
    .await
    .unwrap();
    wait_for_task_done(&rpc, &t2_id).await;

    // Verify no wildcard empty-prefix rules were persisted.
    let listed = rpc
        .request("policy.listRules", json!({}), 5_000)
        .await
        .unwrap();
    let rules = listed["rules"].as_array().unwrap();
    assert!(
        !rules.iter().any(|r| {
            r["program"] == "python3"
                && r["prefixTokens"]
                    .as_array()
                    .is_some_and(|tokens| tokens.is_empty())
        }),
        "policy.listRules must NOT contain python3 wildcard rule: {listed}"
    );
    assert!(
        rules.is_empty(),
        "expected no persisted workspace rules: {listed}"
    );

    // Verify unapproved inline python3 command is NOT auto-allowed.
    let post = rpc
        .request(
            "policy.analyzeCommand",
            json!({
                "command": unapproved_cmd,
                "cwd": repo.to_string_lossy(),
                "autonomyProfile": "A2",
            }),
            5_000,
        )
        .await
        .unwrap();
    assert_eq!(
        post["allowedWithoutGate"], false,
        "unapproved inline script must not be allowedWithoutGate: {post}"
    );
    assert_eq!(
        post["matchedRule"], false,
        "unapproved inline script must not match any rule: {post}"
    );

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn empty_gate_resolve_rejected_for_input_request_and_verify_required_without_closing_gate() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    init_git_repo(&repo);
    let fake_omp = write_fake_omp(tmp.path());

    let sock = std::env::temp_dir().join(format!("ws-empty-gate-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home: home.clone(),
        socket_path: sock.clone(),
        omp_bin: Some(fake_omp.to_string_lossy().to_string()),
        allowed_workspace_roots: vec![repo.clone()],
        ..Default::default()
    })
    .await
    .unwrap();

    let rpc = RpcPipe::connect(&sock).await.unwrap();

    // 1. Secret input_request rejects empty/whitespace note and leaves the gate open.
    std::fs::write(
        repo.join(".fake-plan.json"),
        serde_json::to_string(&json!({
            "uiRequest": {
                "method": "input",
                "title": "Enter Secret Token",
                "isSecret": true,
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let c1 = rpc
        .request(
            "workstation.launch",
            json!({
                "title": "empty secret test",
                "goal": "collect secret",
                "cwd": repo.to_string_lossy(),
                "mode": "autonomy",
                "maxAttempts": 1,
                "verifyCommands": ["true"],
                "isolationMode": "in-place",
                "driverKind": "omp-rpc",
            }),
            5_000,
        )
        .await
        .unwrap();
    let tid1 = c1["taskId"].as_str().unwrap().to_string();
    let g1 = wait_for_open_gate(&rpc, &tid1).await;
    let err_empty = rpc
        .request(
            "gate.resolve",
            json!({
                "gateId": g1["id"],
                "choice": "submit",
                "note": "   ",
                "actionDigest": g1["actionDigest"],
                "expectedRevision": g1["revision"],
            }),
            5_000,
        )
        .await;
    assert!(
        err_empty.is_err(),
        "empty secret input_request submit must be rejected: {err_empty:?}"
    );
    let still_open = rpc
        .request("workstation.mission", json!({"taskId": tid1}), 5_000)
        .await
        .unwrap();
    assert_eq!(still_open["openGates"].as_array().unwrap().len(), 1);
    assert_eq!(still_open["openGates"][0]["id"], g1["id"]);

    // Subsequent valid secret submission succeeds.
    rpc.request(
        "gate.resolve",
        json!({
            "gateId": g1["id"],
            "choice": "submit",
            "note": "real-token-xyz",
            "actionDigest": g1["actionDigest"],
            "expectedRevision": g1["revision"],
        }),
        5_000,
    )
    .await
    .unwrap();
    wait_for_task_done(&rpc, &tid1).await;
    let ui_resp1: Value =
        serde_json::from_str(&std::fs::read_to_string(repo.join(".ui-response.json")).unwrap())
            .unwrap();
    assert_eq!(ui_resp1["value"], "real-token-xyz");

    // 2. Non-secret input_request with prefill allows empty note and delivers prefill.
    std::fs::write(
        repo.join(".fake-plan.json"),
        serde_json::to_string(&json!({
            "uiRequest": {
                "method": "input",
                "title": "Confirm Release Tag",
                "prefill": "v3.1.4",
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let c2 = rpc
        .request(
            "workstation.launch",
            json!({
                "title": "prefill input test",
                "goal": "confirm tag",
                "cwd": repo.to_string_lossy(),
                "mode": "autonomy",
                "maxAttempts": 1,
                "verifyCommands": ["true"],
                "isolationMode": "in-place",
                "driverKind": "omp-rpc",
            }),
            5_000,
        )
        .await
        .unwrap();
    let tid2 = c2["taskId"].as_str().unwrap().to_string();
    let g2 = wait_for_open_gate(&rpc, &tid2).await;
    rpc.request(
        "gate.resolve",
        json!({
            "gateId": g2["id"],
            "choice": "submit",
            "actionDigest": g2["actionDigest"],
            "expectedRevision": g2["revision"],
        }),
        5_000,
    )
    .await
    .unwrap();
    wait_for_task_done(&rpc, &tid2).await;
    let ui_resp2: Value =
        serde_json::from_str(&std::fs::read_to_string(repo.join(".ui-response.json")).unwrap())
            .unwrap();
    assert_eq!(ui_resp2["value"], "v3.1.4");

    // 3. verify_required gate rejects empty provide_and_retry and does not spawn a replacement gate.
    let (vg, _) = handle
        .state
        .store
        .create_gate(
            Some(tid2.clone()),
            "verify_required",
            "缺少独立验收命令",
            "请提供验收命令",
            "high",
            &json!({ "kind": "verify_required" }),
            vec![
                workstation_server::types::GateChoice {
                    id: "provide_and_retry".into(),
                    label: "补充命令后重验".into(),
                    rule_prefixes: Vec::new(),
                },
                workstation_server::types::GateChoice {
                    id: "abort".into(),
                    label: "终止任务".into(),
                    rule_prefixes: Vec::new(),
                },
            ],
            Some("provide_and_retry".into()),
            json!({}),
            None,
        )
        .await
        .unwrap();
    let vg_err = rpc
        .request(
            "gate.resolve",
            json!({
                "gateId": vg.id,
                "choice": "provide_and_retry",
                "note": "  ; \n ",
                "actionDigest": vg.action_digest,
                "expectedRevision": vg.revision,
            }),
            5_000,
        )
        .await;
    assert!(
        vg_err.is_err(),
        "empty verify_required provide_and_retry must be rejected: {vg_err:?}"
    );
    let open_after = handle
        .state
        .store
        .list_gates(Some("open".into()), Some(tid2.clone()), 50)
        .await
        .unwrap();
    assert_eq!(open_after.len(), 1);
    assert_eq!(open_after[0].id, vg.id);
    assert_ne!(open_after[0].title, "补充验收命令不能为空");

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}
