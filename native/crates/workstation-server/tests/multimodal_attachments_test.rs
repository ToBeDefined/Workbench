use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use workstation_server::ServerConfig;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::{ServerHandle, start_server};

// Valid 1x1 transparent PNG
const TINY_PNG_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

const FAKE_MULTIMODAL_OMP_PY: &str = r#"#!/usr/bin/env python3
import sys, json, os, time, threading

args = sys.argv[1:]
cwd = "."
if "--cwd" in args:
    cwd = args[args.index("--cwd") + 1]

frames_path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "omp-frames.jsonl")
cfg_path = os.path.join(cwd, ".omp-cfg.json")
cfg = json.load(open(cfg_path)) if os.path.exists(cfg_path) else {}
lock = threading.Lock()

def record(obj):
    with lock:
        with open(frames_path, "a") as f:
            f.write(json.dumps(obj, ensure_ascii=False) + "\n")

def send(obj):
    with lock:
        sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
        sys.stdout.flush()

send({"type": "ready", "sessionId": "fake-mm-session"})

def finish_prompt(mid, img_count, delay):
    if delay > 0:
        time.sleep(delay)
    send({"type": "message_end", "message": {
        "role": "assistant",
        "content": [{"type": "text", "text": f"received prompt with {img_count} images"}]
    }})
    send({"type": "prompt_result", "id": mid, "status": "completed", "sessionSettled": True})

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
        send({"type": "response", "id": mid, "success": True, "data": {
            "isSettled": True, "isStreaming": False, "hasPendingAsyncWork": False, "queuedMessageCount": 0
        }})
    elif t == "steer":
        record(m)
        send({"type": "response", "id": mid, "success": True})
    elif t == "prompt":
        record(m)
        send({"type": "response", "id": mid, "success": True})
        send({"type": "agent_start"})
        delay = float(cfg.get("turnDelaySec", 0.0))
        img_count = len(m.get("images") or [])
        if delay > 0:
            threading.Thread(target=finish_prompt, args=(mid, img_count, delay), daemon=True).start()
        else:
            finish_prompt(mid, img_count, 0.0)
    elif t == "abort":
        send({"type": "response", "id": mid, "success": True})
"#;

const FAKE_ACP_AGENT_PY: &str = r#"#!/usr/bin/env python3
import sys, json, os

cwd = os.getcwd()
cfg_path = os.path.join(cwd, ".acp-cfg.json")
cfg = json.load(open(cfg_path)) if os.path.exists(cfg_path) else {}
frames_path = os.path.join(cwd, ".acp-frames.jsonl")

def record(obj):
    with open(frames_path, "a") as f:
        f.write(json.dumps(obj, ensure_ascii=False) + "\n")

def send(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    try:
        m = json.loads(raw)
    except Exception:
        continue
    mid = m.get("id")
    method = m.get("method")
    if method == "initialize":
        record(m)
        send({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {
                    "promptCapabilities": {
                        "image": bool(cfg.get("image", True)),
                        "audio": False,
                        "embeddedContext": bool(cfg.get("embeddedContext", True))
                    }
                },
                "agentInfo": {"name": "fake-acp", "version": "1.0"}
            }
        })
    elif method == "session/new":
        record(m)
        send({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "fake-acp-sess-1"}})
    elif method == "session/prompt":
        record(m)
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": "fake-acp-sess-1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "acp ack"}
                }
            }
        })
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}})
    elif method == "session/cancel":
        if mid is not None:
            send({"jsonrpc": "2.0", "id": mid, "result": {}})
"#;

fn write_executable(path: &Path, content: &str) {
    std::fs::write(path, content).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn init_git_repo(dir: &Path) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/app.rs"), "pub fn answer() -> i32 { 1 }\n").unwrap();
    let run = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    };
    run(&["init", "-q"]);
    run(&["config", "user.email", "test@example.com"]);
    run(&["config", "user.name", "Test User"]);
    run(&["add", "."]);
    run(&["commit", "-q", "-m", "initial"]);
    // Leave an uncommitted diff so diff attachments have real patch content
    std::fs::write(dir.join("src/app.rs"), "pub fn answer() -> i32 { 42 }\n").unwrap();
}

async fn start_test_server(tmp: &Path, omp_bin: &Path) -> (ServerHandle, PathBuf) {
    let home = tmp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let sock = tmp.join("ws.sock");
    let cfg = ServerConfig {
        home,
        socket_path: sock.clone(),
        omp_bin: Some(omp_bin.to_string_lossy().into_owned()),
        ..Default::default()
    };
    let handle = start_server(cfg).await.unwrap();
    (handle, sock)
}

async fn wait_for_frames(path: &Path, expected: usize) -> Vec<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(raw) = std::fs::read_to_string(path) {
            let parsed: Vec<Value> = raw
                .lines()
                .filter(|l| !l.trim().is_empty())
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect();
            if parsed.len() >= expected {
                return parsed;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            let raw = std::fs::read_to_string(path).unwrap_or_default();
            panic!("timed out waiting for {expected} frames in {path:?}; got:\n{raw}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn omp_rpc_prompt_and_steer_deliver_images_and_context_and_timeline_stays_compact() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    init_git_repo(&repo);
    std::fs::write(repo.join(".omp-cfg.json"), r#"{"turnDelaySec": 1.5}"#).unwrap();

    let omp_bin = tmp.path().join("fake-omp.py");
    write_executable(&omp_bin, FAKE_MULTIMODAL_OMP_PY);

    let (handle, sock) = start_test_server(tmp.path(), &omp_bin).await;
    let pipe = RpcPipe::connect(&sock).await.unwrap();

    // Launch with file + diff + image attachments
    let launch_res: Value = pipe
        .request(
            "workstation.launch",
            json!({
                "goal": "Inspect screenshot and fix answer()",
                "cwd": repo.to_string_lossy(),
                "mode": "session",
                "isolationMode": "in-place",
                "attachments": [
                    {"type": "file", "path": "src/app.rs"},
                    {"type": "diff", "path": "src/app.rs"},
                    {"type": "image", "name": "bug.png", "mimeType": "image/png", "data": TINY_PNG_B64}
                ]
            }),
            15_000,
        )
        .await
        .unwrap();
    let task_id = launch_res["taskId"].as_str().unwrap().to_string();

    // Wait for initial prompt frame and give run_loop a moment to set turn_in_flight=true
    let frames_path = tmp.path().join("omp-frames.jsonl");
    let frames = wait_for_frames(&frames_path, 1).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let first = &frames[0];
    assert_eq!(first["type"], "prompt");
    let msg = first["message"].as_str().unwrap();
    assert!(msg.contains("Inspect screenshot and fix answer()"));
    assert!(msg.contains("src/app.rs"));
    assert!(msg.contains("pub fn answer() -> i32 { 42 }"));
    assert!(msg.contains("-pub fn answer() -> i32 { 1 }"));
    let imgs = first["images"].as_array().expect("images array on prompt");
    assert_eq!(imgs.len(), 1);
    assert_eq!(imgs[0]["type"], "image");
    assert_eq!(imgs[0]["mimeType"], "image/png");
    assert_eq!(imgs[0]["data"], TINY_PNG_B64);

    // Send a mid-turn steer with an image attachment
    let steer_res: Value = pipe
        .request(
            "prompt.submit",
            json!({
                "taskId": task_id,
                "text": "Also check this second screenshot",
                "mode": "steer",
                "attachments": [
                    {"type": "image", "name": "followup.png", "mimeType": "image/png", "data": TINY_PNG_B64}
                ]
            }),
            15_000,
        )
        .await
        .unwrap();
    assert_eq!(
        steer_res["status"], "steered",
        "expected live mid-turn steer delivery, got {steer_res}"
    );

    let frames = wait_for_frames(&frames_path, 2).await;
    let second = &frames[1];
    assert!(
        second["type"] == "steer" || second["type"] == "prompt",
        "expected steer or follow-up prompt frame, got {second}"
    );
    let steer_imgs = second["images"]
        .as_array()
        .expect("images array on steer/follow-up");
    assert_eq!(steer_imgs.len(), 1);
    assert_eq!(steer_imgs[0]["data"], TINY_PNG_B64);

    // Verify timeline events store compact metadata without raw base64 blobs
    let events_res: Value = pipe
        .request(
            "context.events",
            json!({"taskId": task_id, "limit": 50}),
            15_000,
        )
        .await
        .unwrap();
    let events_str = serde_json::to_string(&events_res).unwrap();
    assert!(
        !events_str.contains(TINY_PNG_B64),
        "timeline events must not persist raw base64 image payloads"
    );
    let events = events_res["events"].as_array().unwrap();
    let prompt_ev = events
        .iter()
        .find(|e| e["type"] == "prompt_submitted")
        .expect("prompt_submitted event present");
    let att_meta = prompt_ev["payload"]["attachments"]
        .as_array()
        .expect("compact attachment metadata in prompt_submitted");
    assert_eq!(att_meta.len(), 3);

    handle.shutdown().await;
}

#[tokio::test]
async fn queued_steer_attachments_persist_across_sqlite_and_replay_on_next_turn() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    init_git_repo(&repo);

    let omp_bin = tmp.path().join("fake-omp.py");
    write_executable(&omp_bin, FAKE_MULTIMODAL_OMP_PY);

    let (handle, sock) = start_test_server(tmp.path(), &omp_bin).await;
    let pipe = RpcPipe::connect(&sock).await.unwrap();

    // Launch with autoStart=false so attachments are persisted in steer_items
    let launch_res: Value = pipe
        .request(
            "workstation.launch",
            json!({
                "goal": "Deferred multimodal task",
                "cwd": repo.to_string_lossy(),
                "mode": "session",
                "isolationMode": "in-place",
                "autoStart": false,
                "attachments": [
                    {"type": "file", "path": "src/app.rs"},
                    {"type": "image", "name": "queued.png", "mimeType": "image/png", "data": TINY_PNG_B64}
                ]
            }),
            15_000,
        )
        .await
        .unwrap();
    let task_id = launch_res["taskId"].as_str().unwrap().to_string();

    // Verify SQLite steer_items persisted attachments_json
    let db = workstation_server::db::Db::open(&tmp.path().join("home/workstation-server.db"))
        .await
        .unwrap();
    let probe_store = workstation_server::store::Store::new(
        db.clone(),
        std::sync::Arc::new(workstation_server::hub::Hub::new()),
    );
    let queued = probe_store
        .repos
        .gates
        .peek_queued_steer_items(&task_id, 10)
        .await
        .unwrap_or_default();
    assert_eq!(queued.len(), 1, "expected 1 queued steer item in SQLite");
    assert_eq!(
        queued[0].attachments.len(),
        2,
        "both queued attachments persisted in SQLite"
    );
    drop(probe_store);
    db.close().await;

    // Now start the task by submitting a prompt (loop drains queued steer_items!)
    let _res: Value = pipe
        .request(
            "prompt.submit",
            json!({
                "taskId": task_id,
                "text": "Start now",
                "mode": "auto"
            }),
            15_000,
        )
        .await
        .unwrap();

    let frames = wait_for_frames(&tmp.path().join("omp-frames.jsonl"), 1).await;
    // One of the delivered prompt frames must carry the persisted image + file context
    let has_queued_image = frames.iter().any(|f| {
        f["images"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|img| img["data"] == TINY_PNG_B64))
            && f["message"]
                .as_str()
                .is_some_and(|m| m.contains("pub fn answer() -> i32 { 42 }"))
    });
    assert!(
        has_queued_image,
        "expected persisted queued attachments to replay on turn; frames={frames:?}"
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn server_rejects_invalid_attachments_and_sensitive_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    init_git_repo(&repo);

    let omp_bin = tmp.path().join("fake-omp.py");
    write_executable(&omp_bin, FAKE_MULTIMODAL_OMP_PY);

    let (handle, sock) = start_test_server(tmp.path(), &omp_bin).await;
    let pipe = RpcPipe::connect(&sock).await.unwrap();

    // 1. Unsupported MIME type
    let err = pipe
        .request(
            "workstation.launch",
            json!({
                "goal": "Bad mime",
                "cwd": repo.to_string_lossy(),
                "mode": "session",
                "attachments": [
                    {"type": "image", "name": "doc.pdf", "mimeType": "application/pdf", "data": TINY_PNG_B64}
                ]
            }),
            15_000,
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("mime") || err.to_string().contains("unsupported"),
        "expected unsupported mime error, got {err}"
    );

    // 2. Oversized image (> 4 MiB)
    let big_bytes = vec![0u8; 4 * 1024 * 1024 + 64];
    let big_b64 = STANDARD.encode(&big_bytes);
    let err = pipe
        .request(
            "workstation.launch",
            json!({
                "goal": "Too big",
                "cwd": repo.to_string_lossy(),
                "mode": "session",
                "attachments": [
                    {"type": "image", "name": "huge.png", "mimeType": "image/png", "data": big_b64}
                ]
            }),
            15_000,
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("limit") || err.to_string().contains("exceeds"),
        "expected size limit error, got {err}"
    );

    // 3. Too many attachments (> 8)
    let many: Vec<Value> = (0..9)
        .map(|i| json!({"type": "file", "path": format!("src/f{i}.rs")}))
        .collect();
    let err = pipe
        .request(
            "workstation.launch",
            json!({
                "goal": "Too many",
                "cwd": repo.to_string_lossy(),
                "mode": "session",
                "attachments": many
            }),
            15_000,
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("too many"),
        "expected too many attachments error, got {err}"
    );

    // 4. Path traversal & sensitive directory
    for bad_path in ["../secret.txt", ".git/config", ".ssh/id_rsa"] {
        let err = pipe
            .request(
                "workstation.launch",
                json!({
                    "goal": "Bad path",
                    "cwd": repo.to_string_lossy(),
                    "mode": "session",
                    "attachments": [
                        {"type": "file", "path": bad_path}
                    ]
                }),
                15_000,
            )
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("denied")
                || err.to_string().contains("escape")
                || err.to_string().contains("sensitive"),
            "expected path rejection for {bad_path}, got {err}"
        );
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn acp_driver_negotiates_capabilities_and_downgrades_when_unsupported() {
    let tmp = tempfile::tempdir().unwrap();
    let repo_full = tmp.path().join("repo_full");
    let repo_downgrade = tmp.path().join("repo_downgrade");
    init_git_repo(&repo_full);
    init_git_repo(&repo_downgrade);

    let acp_bin = tmp.path().join("fake-acp.py");
    write_executable(&acp_bin, FAKE_ACP_AGENT_PY);
    let omp_bin = tmp.path().join("fake-omp.py");
    write_executable(&omp_bin, FAKE_MULTIMODAL_OMP_PY);

    let (handle, sock) = start_test_server(tmp.path(), &omp_bin).await;
    let pipe = RpcPipe::connect(&sock).await.unwrap();
    let driver_spec = format!("acp:{}", acp_bin.display());

    // Case 1: ACP agent supports image + embeddedContext
    std::fs::write(
        repo_full.join(".acp-cfg.json"),
        r#"{"image": true, "embeddedContext": true}"#,
    )
    .unwrap();
    let _res1: Value = pipe
        .request(
            "workstation.launch",
            json!({
                "goal": "Analyze UI bug",
                "cwd": repo_full.to_string_lossy(),
                "mode": "session",
                "isolationMode": "in-place",
                "driverKind": driver_spec,
                "attachments": [
                    {"type": "file", "path": "src/app.rs"},
                    {"type": "image", "name": "ui.png", "mimeType": "image/png", "data": TINY_PNG_B64}
                ]
            }),
            15_000,
        )
        .await
        .unwrap();

    let frames1 = wait_for_frames(&repo_full.join(".acp-frames.jsonl"), 3).await;
    let prompt1 = frames1
        .iter()
        .find(|f| f["method"] == "session/prompt")
        .expect("session/prompt sent");
    let blocks1 = prompt1["params"]["prompt"].as_array().unwrap();
    assert!(
        blocks1
            .iter()
            .any(|b| b["type"] == "image" && b["data"] == TINY_PNG_B64),
        "expected native ACP image ContentBlock, got {blocks1:?}"
    );
    assert!(
        blocks1.iter().any(|b| b["type"] == "resource"
            && b["resource"]["text"]
                .as_str()
                .is_some_and(|t| t.contains("pub fn answer() -> i32 { 42 }"))),
        "expected embedded ACP resource ContentBlock, got {blocks1:?}"
    );

    // Case 2: ACP agent does NOT support image or embeddedContext -> downgrade + system_notice
    std::fs::write(
        repo_downgrade.join(".acp-cfg.json"),
        r#"{"image": false, "embeddedContext": false}"#,
    )
    .unwrap();
    let res2: Value = pipe
        .request(
            "workstation.launch",
            json!({
                "goal": "Analyze UI bug without image support",
                "cwd": repo_downgrade.to_string_lossy(),
                "mode": "session",
                "isolationMode": "in-place",
                "driverKind": driver_spec,
                "attachments": [
                    {"type": "file", "path": "src/app.rs"},
                    {"type": "image", "name": "ui.png", "mimeType": "image/png", "data": TINY_PNG_B64}
                ]
            }),
            15_000,
        )
        .await
        .unwrap();
    let task2 = res2["taskId"].as_str().unwrap().to_string();

    let frames2 = wait_for_frames(&repo_downgrade.join(".acp-frames.jsonl"), 3).await;
    let prompt2 = frames2
        .iter()
        .find(|f| f["method"] == "session/prompt")
        .expect("session/prompt sent");
    let blocks2 = prompt2["params"]["prompt"].as_array().unwrap();
    assert!(
        !blocks2.iter().any(|b| b["type"] == "image"),
        "unsupported ACP agent must not receive image block; got {blocks2:?}"
    );
    assert!(
        blocks2.iter().any(|b| b["type"] == "resource_link"),
        "unsupported embeddedContext should downgrade file to resource_link; got {blocks2:?}"
    );
    assert!(
        blocks2.iter().any(|b| b["type"] == "text"
            && b["text"]
                .as_str()
                .is_some_and(|t| t.contains("omitted") || t.contains("ui.png"))),
        "unsupported image should downgrade to safe text summary; got {blocks2:?}"
    );

    // Wait briefly for timeline system_notice event
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_notice = false;
    while tokio::time::Instant::now() < deadline {
        let evs: Value = pipe
            .request(
                "context.events",
                json!({"taskId": task2, "limit": 50}),
                15_000,
            )
            .await
            .unwrap();
        if evs["events"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|e| e["type"] == "system_notice"))
        {
            saw_notice = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        saw_notice,
        "expected system_notice timeline event explaining ACP attachment downgrade"
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn acp_stdio_advertises_capabilities_and_forwards_multimodal_blocks() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    init_git_repo(&repo);

    let omp_bin = tmp.path().join("fake-omp.py");
    write_executable(&omp_bin, FAKE_MULTIMODAL_OMP_PY);

    let (handle, sock) = start_test_server(tmp.path(), &omp_bin).await;
    let server_bin = env!("CARGO_BIN_EXE_workstation-server");

    let mut child = tokio::process::Command::new(server_bin)
        .args(["acp-stdio", "--socket", &sock.to_string_lossy()])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn workstation-server acp-stdio");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap()).lines();

    // 1. initialize
    stdin
        .write_all(
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":1}}\n",
        )
        .await
        .unwrap();
    stdin.flush().await.unwrap();
    let init_line = tokio::time::timeout(Duration::from_secs(5), stdout.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let init_resp: Value = serde_json::from_str(&init_line).unwrap();
    let caps = &init_resp["result"]["agentCapabilities"]["promptCapabilities"];
    assert_eq!(caps["image"], true);
    assert_eq!(caps["audio"], false);
    assert_eq!(caps["embeddedContext"], true);

    // 2. session/new
    let new_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "session/new",
        "params": {
            "cwd": repo.to_string_lossy()
        }
    });
    stdin
        .write_all(format!("{new_req}\n").as_bytes())
        .await
        .unwrap();
    stdin.flush().await.unwrap();
    let new_line = tokio::time::timeout(Duration::from_secs(5), stdout.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let new_resp: Value = serde_json::from_str(&new_line).unwrap();
    let session_id = new_resp["result"]["sessionId"]
        .as_str()
        .unwrap()
        .to_string();

    // 3. session/prompt with text + image + resource + resource_link
    let prompt_req = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "session/prompt",
        "params": {
            "sessionId": session_id,
            "prompt": [
                {"type": "text", "text": "Fix the bug shown in this image"},
                {"type": "image", "mimeType": "image/png", "data": TINY_PNG_B64},
                {"type": "resource", "resource": {"uri": format!("file://{}/notes.txt", repo.display()), "mimeType": "text/plain", "text": "embedded context note"}},
                {"type": "resource_link", "uri": format!("file://{}/src/app.rs", repo.display()), "name": "app.rs"}
            ]
        }
    });
    stdin
        .write_all(format!("{prompt_req}\n").as_bytes())
        .await
        .unwrap();
    stdin.flush().await.unwrap();

    // Wait for fake omp driver to receive the forwarded multimodal prompt
    let frames = wait_for_frames(&tmp.path().join("omp-frames.jsonl"), 1).await;
    let first = &frames[0];
    let msg = first["message"].as_str().unwrap();
    assert!(
        msg.contains("Fix the bug shown in this image"),
        "missing text in frame: {first}"
    );
    assert!(
        msg.contains("embedded context note"),
        "missing embedded resource in frame: {first}"
    );
    let imgs = first["images"].as_array().unwrap();
    assert_eq!(imgs.len(), 1);
    assert_eq!(imgs[0]["data"], TINY_PNG_B64);

    let _ = child.kill().await;
    handle.shutdown().await;
}
