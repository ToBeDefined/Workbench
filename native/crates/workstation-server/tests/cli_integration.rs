use serde_json::{Value, json};
use std::process::Command;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixListener;
use workstation_server::ndjson::write_json_line;

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_workstation")
}

#[test]
fn missing_socket_prints_human_error_with_recovery_hints_to_stderr_and_exits_4() {
    let dir = tempfile::tempdir().unwrap();
    let missing_sock = dir.path().join("nonexistent.sock");

    let out = Command::new(cli_bin())
        .args(["--socket", missing_sock.to_str().unwrap(), "list"])
        .output()
        .expect("run workstation cli");

    assert_eq!(out.status.code(), Some(4));
    assert!(
        out.stdout.is_empty(),
        "stdout must be empty on error, got: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("BRIDGE_UNAVAILABLE"), "stderr: {stderr}");
    assert!(
        stderr.contains(&missing_sock.display().to_string()),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("make install-local"), "stderr: {stderr}");
    assert!(
        stderr.contains("bash scripts/run-demo.sh"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("--socket <path>"), "stderr: {stderr}");
}

#[test]
fn missing_socket_with_json_flag_prints_json_error_envelope_to_stderr_and_exits_4() {
    let dir = tempfile::tempdir().unwrap();
    let missing_sock = dir.path().join("nonexistent.sock");

    let out = Command::new(cli_bin())
        .args(["--json", "--socket", missing_sock.to_str().unwrap(), "list"])
        .output()
        .expect("run workstation cli");

    assert_eq!(out.status.code(), Some(4));
    assert!(
        out.stdout.is_empty(),
        "stdout must be empty on error, got: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    let parsed: Value = serde_json::from_str(stderr.trim())
        .unwrap_or_else(|e| panic!("stderr is not valid JSON ({e}): {stderr}"));
    assert_eq!(parsed["ok"], false);
    assert_eq!(parsed["code"], "BRIDGE_UNAVAILABLE");
    assert!(
        parsed["message"]
            .as_str()
            .unwrap()
            .contains(&missing_sock.display().to_string())
    );
    let hint = parsed["hint"].as_str().unwrap();
    assert!(hint.contains("make install-local"));
    assert!(hint.contains("bash scripts/run-demo.sh"));
    assert!(hint.contains("--socket <path>"));
}

async fn spawn_mock_rpc_server(
    sock_path: &std::path::Path,
    handler: impl Fn(&str, &Value) -> Value + Send + Sync + 'static,
) -> tokio::task::JoinHandle<()> {
    let listener = UnixListener::bind(sock_path).expect("bind mock unix socket");
    let handler = std::sync::Arc::new(handler);
    tokio::spawn(async move {
        if let Ok((stream, _)) = listener.accept().await {
            let (r, mut w) = tokio::io::split(stream);
            let mut reader = BufReader::new(r);
            let mut line = String::new();
            while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                if let Ok(req) = serde_json::from_str::<Value>(&line) {
                    let id = req.get("id").cloned().unwrap_or(Value::Null);
                    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
                    let mut resp = handler(method, &params);
                    if let Some(obj) = resp.as_object_mut() {
                        obj.insert("id".to_string(), id);
                    }
                    let _ = write_json_line(&mut w, &resp).await;
                }
                line.clear();
            }
        }
    })
}

#[tokio::test]
async fn gate_resolve_without_choice_and_no_recommendation_prints_english_error_to_stderr_and_exits_2()
 {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("mock-gate.sock");
    let server = spawn_mock_rpc_server(&sock, |method, _| {
        assert_eq!(method, "gate.list");
        json!({
            "result": {
                "gates": [{
                    "id": "gate_42",
                    "status": "open",
                    "choices": [
                        { "id": "approve", "label": "Approve" },
                        { "id": "reject", "label": "Reject" }
                    ]
                }]
            }
        })
    })
    .await;

    let sock_str = sock.to_str().unwrap().to_string();
    let out = tokio::task::spawn_blocking(move || {
        Command::new(cli_bin())
            .args(["--socket", &sock_str, "gate", "resolve", "gate_42"])
            .output()
            .expect("run workstation cli")
    })
    .await
    .unwrap();

    server.await.unwrap();

    assert_eq!(out.status.code(), Some(2));
    assert!(
        out.stdout.is_empty(),
        "stdout must be empty, got: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("CHOICE_REQUIRED"), "stderr: {stderr}");
    assert!(stderr.contains("approve, reject"), "stderr: {stderr}");
    assert!(
        !stderr.contains("未指定") && !stderr.contains("门禁"),
        "stderr must be English, got: {stderr}"
    );
}

#[tokio::test]
async fn lifecycle_pause_supports_human_and_json_output_and_rpc_errors_go_to_stderr() {
    let dir = tempfile::tempdir().unwrap();

    // 1. Human mode success
    let sock1 = dir.path().join("mock-pause-human.sock");
    let s1 = spawn_mock_rpc_server(&sock1, |method, params| {
        assert_eq!(method, "task.pause");
        assert_eq!(params["taskId"], "task_1");
        json!({ "result": { "task": { "id": "task_1", "status": "paused" }, "status": "paused" } })
    })
    .await;
    let sock1_str = sock1.to_str().unwrap().to_string();
    let out1 = tokio::task::spawn_blocking(move || {
        Command::new(cli_bin())
            .args(["--socket", &sock1_str, "pause", "task_1"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    s1.await.unwrap();
    assert_eq!(out1.status.code(), Some(0));
    assert!(out1.stderr.is_empty());
    let stdout1 = String::from_utf8_lossy(&out1.stdout);
    assert!(stdout1.contains("Paused task task_1"), "stdout: {stdout1}");

    // 2. JSON mode success
    let sock2 = dir.path().join("mock-pause-json.sock");
    let s2 = spawn_mock_rpc_server(&sock2, |method, params| {
        assert_eq!(method, "task.pause");
        assert_eq!(params["taskId"], "task_1");
        json!({ "result": { "task": { "id": "task_1", "status": "paused" }, "status": "paused" } })
    })
    .await;
    let sock2_str = sock2.to_str().unwrap().to_string();
    let out2 = tokio::task::spawn_blocking(move || {
        Command::new(cli_bin())
            .args(["--json", "--socket", &sock2_str, "pause", "task_1"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    s2.await.unwrap();
    assert_eq!(out2.status.code(), Some(0));
    assert!(out2.stderr.is_empty());
    let parsed2: Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(parsed2["status"], "paused");

    // 3. RPC error -> stderr, exit 3
    let sock3 = dir.path().join("mock-rpc-err.sock");
    let s3 = spawn_mock_rpc_server(&sock3, |_method, _params| {
        json!({
            "error": {
                "code": "NOT_FOUND",
                "message": "task not found",
                "reasonCode": "task_missing"
            }
        })
    })
    .await;
    let sock3_str = sock3.to_str().unwrap().to_string();
    let out3 = tokio::task::spawn_blocking(move || {
        Command::new(cli_bin())
            .args(["--json", "--socket", &sock3_str, "pause", "missing_task"])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    s3.await.unwrap();
    assert_eq!(out3.status.code(), Some(3));
    assert!(out3.stdout.is_empty());
    let parsed3: Value = serde_json::from_slice(&out3.stderr).unwrap();
    assert_eq!(parsed3["ok"], false);
    assert_eq!(parsed3["code"], "NOT_FOUND");
    assert_eq!(parsed3["reasonCode"], "task_missing");
    assert!(parsed3["hint"].is_string());
}
