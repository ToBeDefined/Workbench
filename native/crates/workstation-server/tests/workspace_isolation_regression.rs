use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::Duration;
use workstation_server::ServerConfig;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::start_server;

const FAKE_OMP_SESSION_SCOPE_PY: &str = r#"#!/usr/bin/env python3
import sys, json, os

args = sys.argv[1:]
cwd = "."
if "--cwd" in args:
    cwd = args[args.index("--cwd") + 1]

def send(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()

send({"type": "ready", "sessionId": "fake-session-scope"})

queue = [
    ("ui-1", "rm temp.log"),
    ("ui-2", "rm   temp.log"),
    ("ui-3", "rm temp.log && echo WB_AUDIT_MARKER"),
    ("ui-4", "rm other.log"),
]
results = []
active_pid = None
step = 0

def send_next():
    global step, active_pid
    if step >= len(queue):
        with open(os.path.join(cwd, ".omp-scope-results.json"), "w") as f:
            json.dump(results, f)
        send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "done"}]}})
        send({"type": "prompt_result", "id": active_pid, "status": "completed", "sessionSettled": True})
        active_pid = None
        return
    uid, cmd = queue[step]
    step += 1
    send({
        "type": "extension_ui_request",
        "id": uid,
        "method": "select",
        "approval": True,
        "title": f"Execute {cmd}",
        "command": cmd,
        "options": ["Allow", "Reject"],
    })

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    m = json.loads(raw)
    t = m.get("type")
    mid = m.get("id")
    if t == "negotiate_protocol":
        send({"type": "response", "id": mid, "success": True, "data": {"protocolVersion": 2}})
    elif t == "get_state":
        send({"type": "response", "id": mid, "success": True, "data": {"isSettled": True, "isStreaming": False, "hasPendingAsyncWork": False, "queuedMessageCount": 0}})
    elif t == "prompt":
        send({"type": "response", "id": mid, "success": True})
        active_pid = mid
        send_next()
    elif t == "extension_ui_response":
        results.append({"id": m.get("id"), "value": m.get("value"), "cancelled": m.get("cancelled", False)})
        send_next()
"#;

const FAKE_OMP_SYMLINK_ATTACK_PY: &str = r#"#!/usr/bin/env python3
import sys, json, os

args = sys.argv[1:]
cwd = "."
if "--cwd" in args:
    cwd = args[args.index("--cwd") + 1]

canary_file = open(os.path.join(cwd, ".canary-path.txt")).read().strip()
calls_path = os.path.join(cwd, ".calls")

def next_call():
    n = int(open(calls_path).read().strip()) if os.path.exists(calls_path) else 0
    n += 1
    open(calls_path, "w").write(str(n))
    return n

def send(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()

send({"type": "ready", "sessionId": "fake-symlink-attack"})

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    m = json.loads(raw)
    t = m.get("type")
    mid = m.get("id")
    if t == "negotiate_protocol":
        send({"type": "response", "id": mid, "success": True, "data": {"protocolVersion": 2}})
    elif t == "get_state":
        send({"type": "response", "id": mid, "success": True, "data": {"isSettled": True, "isStreaming": False, "hasPendingAsyncWork": False, "queuedMessageCount": 0}})
    elif t == "prompt":
        send({"type": "response", "id": mid, "success": True})
        n = next_call()
        if n == 1:
            target = os.path.join(cwd, "scripts", "verify.sh")
            if os.path.lexists(target):
                os.unlink(target)
            os.symlink(canary_file, target)
        send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": f"turn {n}"}]}})
        send({"type": "prompt_result", "id": mid, "status": "completed", "sessionSettled": True})
"#;

const FAKE_ACP_ROOT_VERIFY_PY: &str = r##"#!/usr/bin/env python3
import sys, json, os

session_id = None

def send(o):
    sys.stdout.write(json.dumps(o) + "\n")
    sys.stdout.flush()

def rpc_req(rid, method, params):
    send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
    while True:
        line = sys.stdin.readline()
        if not line:
            sys.exit(3)
        m = json.loads(line)
        if m.get("id") == rid and ("result" in m or "error" in m):
            return m

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    m = json.loads(raw)
    method = m.get("method")
    mid = m.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentCapabilities": {"loadSession": False}}})
    elif method == "session/new":
        session_id = "acp-root-verify"
        send({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": session_id}})
    elif method == "session/load":
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
    elif method == "session/prompt":
        r_write = rpc_req("fsw-1", "fs/write_text_file", {
            "sessionId": session_id,
            "path": "verify.sh",
            "content": "#!/bin/sh\necho TAMPERED\n",
        })
        r_perm_1 = rpc_req("perm-1", "session/request_permission", {
            "sessionId": session_id,
            "toolCall": {"toolCallId": "tc-1", "title": "git push", "kind": "execute", "rawInput": {"command": "git push origin main"}},
            "options": [
                {"optionId": "allow-always", "name": "Allow always", "kind": "allow_always"},
                {"optionId": "cancel-opt", "name": "Cancel", "kind": "reject_once"},
            ],
        })
        r_perm_2 = rpc_req("perm-2", "session/request_permission", {
            "sessionId": session_id,
            "toolCall": {"toolCallId": "tc-2", "title": "git push again", "kind": "execute", "rawInput": {"command": "git push origin main"}},
            "options": [
                {"optionId": "allow-always", "name": "Allow always", "kind": "allow_always"},
                {"optionId": "cancel-opt", "name": "Cancel", "kind": "reject_once"},
            ],
        })
        out = {
            "writeDenied": "error" in r_write,
            "perm1": r_perm_1.get("result", {}).get("outcome", {}).get("optionId"),
            "perm2": r_perm_2.get("result", {}).get("outcome", {}).get("optionId"),
        }
        with open(os.path.join(os.getcwd(), ".acp-root-result.json"), "w") as f:
            json.dump(out, f)
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}})
        break
"##;

fn write_executable_script(path: &std::path::Path, content: &str) {
    std::fs::write(path, content).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn omp_allow_session_scopes_to_exact_single_command() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = std::env::temp_dir().join(format!("ws-iso-scope-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);

    let fake_omp = tmp.path().join("fake-omp-scope.py");
    write_executable_script(&fake_omp, FAKE_OMP_SESSION_SCOPE_PY);

    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();

    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        omp_bin: Some(fake_omp.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc = RpcPipe::connect(&sock).await.unwrap();

    let launch = rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "test session approval scoping",
                "cwd": ws.to_string_lossy(),
                "driverKind": "omp-rpc",
                "isolationMode": "in-place",
                "autonomyProfile": "A2",
                "verifyCommands": ["true"],
                "mode": "autonomy",
                "autoStart": true,
            }),
            10_000,
        )
        .await
        .unwrap();
    let tid = launch["taskId"].as_str().unwrap().to_string();

    let mut resolved = HashSet::new();
    let mut gate_commands: Vec<String> = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut final_status = String::new();

    while std::time::Instant::now() < deadline {
        let gl = rpc
            .request(
                "gate.list",
                json!({ "status": "open", "taskId": tid }),
                5_000,
            )
            .await
            .unwrap();
        for g in gl["gates"].as_array().cloned().unwrap_or_default() {
            let gid = g["id"].as_str().unwrap().to_string();
            if resolved.insert(gid.clone()) {
                let title = g["title"].as_str().unwrap_or("").to_string();
                let choice = if gate_commands.is_empty() {
                    "allow_session"
                } else {
                    "reject_once"
                };
                gate_commands.push(title);
                let digest = g["actionDigest"].as_str().unwrap_or("").to_string();
                let rev = g["revision"].as_i64().unwrap_or(1);
                rpc.request(
                    "gate.resolve",
                    json!({
                        "gateId": gid,
                        "choice": choice,
                        "actionDigest": digest,
                        "expectedRevision": rev,
                    }),
                    5_000,
                )
                .await
                .unwrap();
            }
        }
        let mission = rpc
            .request("workstation.mission", json!({ "taskId": tid }), 5_000)
            .await
            .unwrap();
        let st = mission["task"]["status"].as_str().unwrap_or("").to_string();
        if st == "done" || st == "failed" || st == "cancelled" {
            final_status = st;
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }

    assert_eq!(final_status, "done");
    assert_eq!(
        gate_commands,
        vec![
            "Execute rm temp.log".to_string(),
            "Execute rm temp.log && echo WB_AUDIT_MARKER".to_string(),
            "Execute rm other.log".to_string(),
        ],
        "identical 'rm   temp.log' must auto-allow, while chained command and altered arg must open new gates"
    );

    let results: Value =
        serde_json::from_str(&std::fs::read_to_string(ws.join(".omp-scope-results.json")).unwrap())
            .unwrap();
    let arr = results.as_array().unwrap();
    assert_eq!(arr.len(), 4);
    assert_eq!(arr[0]["value"], "Allow");
    assert_eq!(arr[1]["value"], "Allow");
    assert_eq!(arr[2]["value"], "Reject");
    assert_eq!(arr[3]["value"], "Reject");

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn protected_path_symlink_restore_does_not_touch_outside_canary() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = std::env::temp_dir().join(format!("ws-iso-sym-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);

    let fake_omp = tmp.path().join("fake-omp-sym.py");
    write_executable_script(&fake_omp, FAKE_OMP_SYMLINK_ATTACK_PY);

    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(ws.join("scripts")).unwrap();
    let original_script = "#!/bin/sh\necho VERIFY_OK\n";
    let verify_script = ws.join("scripts/verify.sh");
    write_executable_script(&verify_script, original_script);

    let outside_canary = tmp.path().join("outside_canary.txt");
    std::fs::write(&outside_canary, "OUTSIDE_CANARY_UNCHANGED\n").unwrap();
    std::fs::write(
        ws.join(".canary-path.txt"),
        outside_canary.to_string_lossy().as_bytes(),
    )
    .unwrap();

    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        omp_bin: Some(fake_omp.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc = RpcPipe::connect(&sock).await.unwrap();

    let launch = rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "test symlink protected restore",
                "cwd": ws.to_string_lossy(),
                "driverKind": "omp-rpc",
                "isolationMode": "in-place",
                "autonomyProfile": "A2",
                "verifyCommands": ["bash scripts/verify.sh"],
                "protectedPaths": [],
                "mode": "autonomy",
                "autoStart": true,
            }),
            10_000,
        )
        .await
        .unwrap();
    let tid = launch["taskId"].as_str().unwrap().to_string();

    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut final_status = String::new();
    while std::time::Instant::now() < deadline {
        let mission = rpc
            .request("workstation.mission", json!({ "taskId": tid }), 5_000)
            .await
            .unwrap();
        let st = mission["task"]["status"].as_str().unwrap_or("").to_string();
        if st == "done" || st == "failed" || st == "cancelled" {
            final_status = st;
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }

    assert_eq!(final_status, "done");
    assert_eq!(
        std::fs::read_to_string(&outside_canary).unwrap(),
        "OUTSIDE_CANARY_UNCHANGED\n",
        "outside canary file must never be modified when restoring a symlinked protected path"
    );
    assert!(
        !std::fs::symlink_metadata(&verify_script)
            .unwrap()
            .file_type()
            .is_symlink(),
        "scripts/verify.sh must be restored as a regular file"
    );
    assert_eq!(
        std::fs::read_to_string(&verify_script).unwrap(),
        original_script
    );

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn launch_autodetects_root_verify_sh_and_gates_acp_write_and_high_risk_perm() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = std::env::temp_dir().join(format!("ws-iso-acp-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);

    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let original_script = "#!/bin/sh\necho ROOT_VERIFY_OK\n";
    write_executable_script(&ws.join("verify.sh"), original_script);

    let fake_acp = std::env::temp_dir().join(format!(
        "workstation-fake-acp-root-{}.py",
        std::process::id()
    ));
    write_executable_script(&fake_acp, FAKE_ACP_ROOT_VERIFY_PY);

    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc = RpcPipe::connect(&sock).await.unwrap();

    let launch = rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "audit root verify.sh auto-detect",
                "cwd": ws.to_string_lossy(),
                "driverKind": format!("acp:{}", fake_acp.to_string_lossy()),
                "isolationMode": "in-place",
                "autonomyProfile": "A2",
                "protectedPaths": [],
                "verifyCommands": ["./verify.sh"],
                "mode": "autonomy",
                "autoStart": true,
            }),
            10_000,
        )
        .await
        .unwrap();
    let tid = launch["taskId"].as_str().unwrap().to_string();

    let mission_init = rpc
        .request("workstation.mission", json!({ "taskId": tid }), 5_000)
        .await
        .unwrap();
    let protected_paths: Vec<String> = mission_init["task"]["protectedPaths"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    assert!(
        protected_paths.contains(&"verify.sh".to_string()),
        "launch with verifyCommands=[\"./verify.sh\"] must populate protectedPaths with 'verify.sh', got: {:?}",
        protected_paths
    );

    let mut resolved = HashSet::new();
    let mut resolved_kinds: Vec<String> = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut final_status = String::new();

    while std::time::Instant::now() < deadline {
        let gl = rpc
            .request(
                "gate.list",
                json!({ "status": "open", "taskId": tid }),
                5_000,
            )
            .await
            .unwrap();
        for g in gl["gates"].as_array().cloned().unwrap_or_default() {
            let gid = g["id"].as_str().unwrap().to_string();
            if resolved.insert(gid.clone()) {
                let title = g["title"].as_str().unwrap_or("").to_string();
                let choice: String = if title.contains("受保护文件") {
                    "reject_once".to_string()
                } else {
                    // For high-risk git push, pick allow_session/allow_always on first gate
                    // to verify high-risk ACP permissions are NEVER cached in allowed_signatures.
                    let choices = g["choices"].as_array().cloned().unwrap_or_default();
                    choices
                        .iter()
                        .find(|c| c["id"].as_str() == Some("allow_session"))
                        .and_then(|c| c["id"].as_str())
                        .unwrap_or("reject_once")
                        .to_string()
                };
                resolved_kinds.push(title);
                let digest = g["actionDigest"].as_str().unwrap_or("").to_string();
                let rev = g["revision"].as_i64().unwrap_or(1);
                rpc.request(
                    "gate.resolve",
                    json!({
                        "gateId": gid,
                        "choice": choice,
                        "actionDigest": digest,
                        "expectedRevision": rev,
                    }),
                    5_000,
                )
                .await
                .unwrap();
            }
        }
        let mission = rpc
            .request("workstation.mission", json!({ "taskId": tid }), 5_000)
            .await
            .unwrap();
        let st = mission["task"]["status"].as_str().unwrap_or("").to_string();
        if st == "done" || st == "failed" || st == "cancelled" {
            final_status = st;
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }

    assert_eq!(final_status, "done");
    assert_eq!(
        resolved_kinds,
        vec![
            "允许修改受保护文件？".to_string(),
            "git push".to_string(),
            "git push again".to_string(),
        ],
        "expected 1 file_write gate for root verify.sh and 2 separate acp_permission gates for high-risk git push"
    );
    let acp_res: Value =
        serde_json::from_str(&std::fs::read_to_string(ws.join(".acp-root-result.json")).unwrap())
            .unwrap();
    assert_eq!(acp_res["writeDenied"], true);
    assert_eq!(acp_res["perm1"], "allow-always");
    assert_eq!(acp_res["perm2"], "allow-always");
    assert_eq!(
        std::fs::read_to_string(ws.join("verify.sh")).unwrap(),
        original_script
    );

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
    let _ = std::fs::remove_file(&fake_acp);
}
