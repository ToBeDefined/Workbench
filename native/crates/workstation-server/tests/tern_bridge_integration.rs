use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::start_server;
use workstation_server::ServerConfig;

const FAKE_OK: &str = r#"#!/usr/bin/env python3
import sys, json, os
args = sys.argv[1:]
cwd = args[args.index("--cwd")+1] if "--cwd" in args else "."
def send(o):
    sys.stdout.write(json.dumps(o) + "\n")
    sys.stdout.flush()
send({"type":"ready"})
for line in sys.stdin:
    try: m = json.loads(line)
    except Exception: continue
    t = m.get("type"); mid = m.get("id")
    if t == "negotiate_protocol":
        send({"type":"response","id":mid,"success":True,"data":{"protocolVersion":2}})
    elif t == "get_state":
        send({"type":"response","id":mid,"success":True,"data":{"isSettled":True,"isStreaming":False}})
    elif t == "prompt":
        send({"type":"response","id":mid,"success":True})
        open(os.path.join(cwd, "out.txt"), "w").write("ok\n")
        send({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"完成"}]}})
        send({"type":"prompt_result","id":mid,"status":"completed","sessionSettled":True})
    elif t == "abort":
        send({"type":"response","id":mid,"success":True})
"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tern_luau_bridge_pipe_syncs_live_with_second_client() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let sock = std::env::temp_dir().join(format!("wstb-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let omp = tmp.path().join("fake-omp.py");
    std::fs::write(&omp, FAKE_OK).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&omp, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("out.txt"), "init\n").unwrap();

    let handle = start_server(ServerConfig {
        home: home.clone(),
        socket_path: sock.clone(),
        omp_bin: Some(omp.to_string_lossy().into_owned()),
        wss_bind: None,
        ..Default::default()
    })
    .await
    .unwrap();

    // Spawn native Rust workstation-stdio-bridge binary (zero Node)
    let bridge_bin = env!("CARGO_BIN_EXE_workstation-stdio-bridge");
    let mut child = std::process::Command::new(bridge_bin)
        .arg("--socket")
        .arg(&sock)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn workstation-stdio-bridge");
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();

    let (line_tx, line_rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut r = std::io::BufReader::new(stdout);
        loop {
            let mut l = String::new();
            match r.read_line(&mut l) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if line_tx.send(l).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let write_luau = |v: Value, stdin: &mut std::process::ChildStdin| {
        let mut b = serde_json::to_vec(&v).unwrap();
        b.push(b'\n');
        stdin.write_all(&b).unwrap();
        stdin.flush().unwrap();
    };

    // 1. Luau sends bridge.status
    write_luau(
        json!({ "id": "bc-status", "method": "bridge.status", "params": {} }),
        &mut stdin,
    );
    let l = line_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("bridge.status timeout");
    let v: Value = serde_json::from_str(&l).unwrap();
    assert_eq!(v["id"], "bc-status");
    assert_eq!(v["result"]["ok"], true);

    // 2. Luau subscribes to "mission" channel with task.list snapshot (exact host-store initScopeChannels shape)
    write_luau(
        json!({
            "id": "bc-sub", "method": "bridge.subscribe",
            "params": {
                "channel": "mission", "subscriptionId": "mission",
                "method": "events.subscribe", "params": { "afterSeq": 0 },
                "snapshotMethod": "task.list", "snapshotParams": { "limit": 50 }
            }
        }),
        &mut stdin,
    );

    let mut saw_snapshot_push = false;
    let mut saw_sub_ack = false;
    let dl = Instant::now() + Duration::from_secs(5);
    while Instant::now() < dl && !(saw_snapshot_push && saw_sub_ack) {
        match line_rx.recv_timeout(Duration::from_millis(500)) {
            Ok(line) => {
                let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                if v.get("type").and_then(Value::as_str) == Some("push")
                    && v.get("channel") == Some(&json!("mission"))
                {
                    let d = &v["data"];
                    if d.get("kind").and_then(Value::as_str) == Some("snapshot")
                        && d.get("snapshot").and_then(|s| s.get("tasks")).is_some()
                    {
                        saw_snapshot_push = true;
                    }
                } else if v.get("id") == Some(&json!("bc-sub")) && v.get("result").is_some() {
                    saw_sub_ack = true;
                }
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        }
    }
    assert!(
        saw_snapshot_push && saw_sub_ack,
        "Luau bridge must receive snapshot push and subscribe ack (snap={}, ack={})",
        saw_snapshot_push,
        saw_sub_ack
    );

    // 3. Second client (representing MyGo App on UDS) subscribes before bridge launches a task
    let app_pipe = RpcPipe::connect(&sock).await.unwrap();
    app_pipe.subscribe_events("app_ev", None, 0).await.unwrap();

    // Tern plugin sends workstation.launch over stdio bridge
    write_luau(
        json!({
            "id": "bc-launch", "method": "workstation.launch",
            "params": { "goal": "写 out.txt", "cwd": repo, "isolationMode": "in-place", "verifyCommands": ["test -f out.txt"] }
        }),
        &mut stdin,
    );

    let mut bridge_launch_ok = false;
    let mut bridge_got_event = false;
    let mut app_got_event = false;
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline && !(bridge_launch_ok && bridge_got_event && app_got_event) {
        while let Ok(line) = line_rx.recv_timeout(Duration::from_millis(50)) {
            let v: Value = match serde_json::from_str(&line) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if v.get("id") == Some(&json!("bc-launch")) {
                bridge_launch_ok = v["result"]["mode"] == "autonomy";
            }
            if v.get("type").and_then(Value::as_str) == Some("push")
                && v.get("channel") == Some(&json!("mission"))
            {
                let d = &v["data"];
                if d.get("seq").is_some()
                    && (d.get("type").and_then(Value::as_str) == Some("task_created")
                        || d.get("kind").and_then(Value::as_str).is_some())
                {
                    bridge_got_event = true;
                }
            }
        }
        if let Ok(Some(p)) =
            tokio::time::timeout(Duration::from_millis(100), app_pipe.next_push()).await
        {
            if p.get("data").and_then(|d| d.get("seq")).is_some() {
                app_got_event = true;
            }
        }
    }
    assert!(bridge_launch_ok, "launch over Tern bridge succeeded");
    assert!(
        bridge_got_event,
        "Tern bridge channel must receive live events"
    );
    assert!(
        app_got_event,
        "second UDS client (MyGo App) must receive live events concurrently"
    );

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_file(&sock);
    handle.shutdown().await;
}
