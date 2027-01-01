use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use workstation_desktop::rpc::{ConnectionEvent, RpcTransport, UdsClient, call_typed};

struct ServerGuard {
    child: Child,
    dir: PathBuf,
}

impl Drop for ServerGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn workstation_server_bin() -> PathBuf {
    if let Ok(p) = std::env::var("WORKSTATION_SERVER_BIN") {
        let pb = PathBuf::from(p);
        if pb.exists() {
            return pb;
        }
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest.join("../../native/target/debug/workstation-server")
}

fn unique_temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("workstation-nsh-it-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn uds_client_reconnects_and_calls_real_ws_server() {
    let bin = workstation_server_bin();
    assert!(
        bin.exists(),
        "workstation-server binary missing at {} (build with cargo build -p workstation-server)",
        bin.display()
    );

    let tmp = unique_temp_dir("uds");
    let sock_dir = PathBuf::from(format!("/tmp/wsns-{}", std::process::id()));
    std::fs::create_dir_all(&sock_dir).unwrap();
    let sock = sock_dir.join("workstation.sock");
    let home = tmp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let work = tmp.join("work");
    std::fs::create_dir_all(&work).unwrap();

    // Create UDS client BEFORE server starts -> exercises reconnect lifecycle.
    let statuses = Arc::new(std::sync::Mutex::new(Vec::new()));
    let statuses_cb = statuses.clone();
    let client = UdsClient::new_with_lifecycle(
        sock.to_string_lossy().to_string(),
        Arc::new(move |ev| match ev {
            ConnectionEvent::Connected { .. } => statuses_cb.lock().unwrap().push(true),
            ConnectionEvent::Disconnected { .. } => statuses_cb.lock().unwrap().push(false),
            _ => {}
        }),
        Arc::new(|_, _| {}),
    );

    let stderr_file = std::fs::File::create(tmp.join("server.err")).unwrap();
    let child = Command::new(&bin)
        .arg("serve")
        .arg("--home")
        .arg(&home)
        .arg("--socket")
        .arg(&sock)
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .expect("spawn workstation-server");
    let mut guard = ServerGuard {
        child,
        dir: tmp.clone(),
    };

    let deadline = Instant::now() + Duration::from_secs(10);
    while !client.is_connected() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(60));
    }
    assert!(
        client.is_connected(),
        "UdsClient did not auto-connect to real workstation-server"
    );

    let health: Value = call_typed(
        client.as_ref(),
        "system.health",
        json!({}),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(health["engine"], "rust-workstation-server");

    let launched: Value = call_typed(
        client.as_ref(),
        "workstation.launch",
        json!({
            "goal": "NSH Rust 集成测试只启动不运行任务",
            "mode": "autonomy",
            "cwd": work.to_string_lossy(),
            "isolationMode": "in-place",
            "autoStart": false,
        }),
        Duration::from_secs(10),
    )
    .unwrap();
    let task_id = launched["taskId"].as_str().unwrap().to_string();
    assert!(task_id.starts_with("task_"));

    let ov: Value = call_typed(
        client.as_ref(),
        "workstation.overview",
        json!({"limit": 50}),
        Duration::from_secs(5),
    )
    .unwrap();
    assert!(
        ov["missions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == task_id)
    );

    let m: Value = call_typed(
        client.as_ref(),
        "workstation.mission",
        json!({"taskId": task_id}),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(m["task"]["id"], task_id);

    let _: Value = call_typed(
        client.as_ref(),
        "task.cancel",
        json!({"taskId": task_id}),
        Duration::from_secs(5),
    )
    .unwrap();

    // Restart server on same socket -> UdsClient must reconnect automatically.
    guard.child.kill().unwrap();
    guard.child.wait().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !client.is_connected(),
        "expected disconnected after server kill"
    );

    let stderr_file2 = std::fs::OpenOptions::new()
        .append(true)
        .open(tmp.join("server.err"))
        .unwrap();
    let child2 = Command::new(&bin)
        .arg("serve")
        .arg("--home")
        .arg(&home)
        .arg("--socket")
        .arg(&sock)
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file2))
        .spawn()
        .expect("respawn workstation-server");
    guard.child = child2;

    let deadline2 = Instant::now() + Duration::from_secs(10);
    while !client.is_connected() && Instant::now() < deadline2 {
        std::thread::sleep(Duration::from_millis(80));
    }
    assert!(
        client.is_connected(),
        "UdsClient failed to auto-reconnect after server restart"
    );
    let h2: Value = call_typed(
        client.as_ref(),
        "system.health",
        json!({}),
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(h2["engine"], "rust-workstation-server");

    client.close();
    let _ = std::fs::remove_dir_all(&sock_dir);
}

#[test]
fn uds_live_subscriptions_receive_pushes_with_topic_and_resume_after_restart() {
    let bin = workstation_server_bin();
    assert!(
        bin.exists(),
        "workstation-server binary missing at {} (build with cargo build -p workstation-server)",
        bin.display()
    );

    let tmp = unique_temp_dir("uds-sub");
    let sock_dir = PathBuf::from(format!("/tmp/wsnsub-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&sock_dir);
    std::fs::create_dir_all(&sock_dir).unwrap();
    let sock = sock_dir.join("workstation.sock");
    let home = tmp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let work = tmp.join("work");
    std::fs::create_dir_all(&work).unwrap();

    let pushes: Arc<std::sync::Mutex<Vec<(String, Value)>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let pushes_cb = pushes.clone();
    let open_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let open_cb = open_count.clone();

    let stderr_file = std::fs::File::create(tmp.join("server.err")).unwrap();
    let child = Command::new(&bin)
        .arg("serve")
        .arg("--home")
        .arg(&home)
        .arg("--socket")
        .arg(&sock)
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .expect("spawn workstation-server");
    let mut guard = ServerGuard {
        child,
        dir: tmp.clone(),
    };

    let client = UdsClient::new_with_lifecycle(
        sock.to_string_lossy().to_string(),
        Arc::new(move |ev| {
            if matches!(ev, ConnectionEvent::Connected { .. }) {
                open_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }),
        Arc::new(move |ch, data| pushes_cb.lock().unwrap().push((ch, data))),
    );

    let deadline = Instant::now() + Duration::from_secs(10);
    while !client.is_connected() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(client.is_connected(), "UdsClient failed to connect");

    let _: Value = call_typed(
        client.as_ref(),
        "bridge.subscribe",
        json!({
            "channel": "workstation_domain_events",
            "subscriptionId": "workstation_domain_events_1",
            "method": "events.subscribe",
            "params": {"channel": "workstation_domain_events"},
            "afterSeq": 0,
        }),
        Duration::from_secs(5),
    )
    .unwrap();
    let _: Value = call_typed(
        client.as_ref(),
        "live.subscribe",
        json!({"channel": "workstation_hub_push", "topic": "*"}),
        Duration::from_secs(5),
    )
    .unwrap();

    let t1: Value = call_typed(
        client.as_ref(),
        "workstation.launch",
        json!({
            "goal": "UDS live push task 1",
            "mode": "session",
            "cwd": work.to_string_lossy(),
            "autoStart": false,
        }),
        Duration::from_secs(10),
    )
    .unwrap();
    let tid1 = t1["taskId"].as_str().unwrap().to_string();

    let _: Value = call_typed(
        client.as_ref(),
        "task.cancel",
        json!({"taskId": tid1}),
        Duration::from_secs(5),
    )
    .unwrap();

    let mut max_seq_before = 0i64;
    let mut saw_overview_topic = false;
    let wait1 = Instant::now() + Duration::from_secs(5);
    while Instant::now() < wait1 {
        {
            let guard_p = pushes.lock().unwrap();
            for (ch, data) in guard_p.iter() {
                if ch == "workstation_domain_events" {
                    if let Some(sq) = data.get("seq").and_then(Value::as_i64) {
                        max_seq_before = max_seq_before.max(sq);
                    }
                } else if ch == "workstation_hub_push"
                    && data.get("_topic") == Some(&json!("overview"))
                    && data.get("reason") == Some(&json!("task_cancelled"))
                {
                    saw_overview_topic = true;
                }
            }
        }
        if max_seq_before > 0 && saw_overview_topic {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(
        max_seq_before > 0,
        "expected workstation_domain_events push with seq > 0"
    );
    assert!(
        saw_overview_topic,
        "expected workstation_hub_push overview frame with _topic attached"
    );

    // Restart server on the same home/socket and verify gap-free afterSeq resume.
    let opens_before = open_count.load(std::sync::atomic::Ordering::SeqCst);
    guard.child.kill().unwrap();
    guard.child.wait().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!client.is_connected());

    pushes.lock().unwrap().clear();

    let stderr_file2 = std::fs::OpenOptions::new()
        .append(true)
        .open(tmp.join("server.err"))
        .unwrap();
    guard.child = Command::new(&bin)
        .arg("serve")
        .arg("--home")
        .arg(&home)
        .arg("--socket")
        .arg(&sock)
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file2))
        .spawn()
        .expect("respawn workstation-server");

    let deadline2 = Instant::now() + Duration::from_secs(10);
    while (!client.is_connected()
        || open_count.load(std::sync::atomic::Ordering::SeqCst) <= opens_before)
        && Instant::now() < deadline2
    {
        std::thread::sleep(Duration::from_millis(60));
    }
    assert!(
        client.is_connected()
            && open_count.load(std::sync::atomic::Ordering::SeqCst) > opens_before,
        "UdsClient did not fire on_open after server restart"
    );

    let _: Value = call_typed(
        client.as_ref(),
        "bridge.subscribe",
        json!({
            "channel": "workstation_domain_events",
            "subscriptionId": "workstation_domain_events_2",
            "method": "events.subscribe",
            "params": {"channel": "workstation_domain_events"},
            "afterSeq": max_seq_before,
        }),
        Duration::from_secs(5),
    )
    .unwrap();

    let _: Value = call_typed(
        client.as_ref(),
        "workstation.launch",
        json!({
            "goal": "UDS live push task 2 after restart",
            "mode": "session",
            "cwd": work.to_string_lossy(),
            "autoStart": false,
        }),
        Duration::from_secs(10),
    )
    .unwrap();

    let mut resumed_seqs = Vec::new();
    let wait2 = Instant::now() + Duration::from_secs(5);
    while Instant::now() < wait2 {
        {
            let guard_p = pushes.lock().unwrap();
            resumed_seqs = guard_p
                .iter()
                .filter(|(ch, _)| ch == "workstation_domain_events")
                .filter_map(|(_, d)| d.get("seq").and_then(Value::as_i64))
                .collect();
        }
        if !resumed_seqs.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(
        !resumed_seqs.is_empty(),
        "expected live domain events after server restart resume"
    );
    assert!(
        resumed_seqs.iter().all(|&s| s > max_seq_before),
        "afterSeq resume must not replay old events <= {max_seq_before}, got {resumed_seqs:?}"
    );
    assert_eq!(
        resumed_seqs[0],
        max_seq_before + 1,
        "afterSeq resume must be gap-free starting at {}, got {:?}",
        max_seq_before + 1,
        resumed_seqs
    );

    client.close();
    let _ = std::fs::remove_dir_all(&sock_dir);
}

#[test]
fn uds_fetch_capabilities_returns_manifest_with_modules_and_drivers() {
    let bin = workstation_server_bin();
    assert!(
        bin.exists(),
        "workstation-server binary missing at {}",
        bin.display()
    );

    let tmp = unique_temp_dir("uds-caps");
    let sock_dir = PathBuf::from(format!("/tmp/wsncap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&sock_dir);
    std::fs::create_dir_all(&sock_dir).unwrap();
    let sock = sock_dir.join("workstation.sock");
    let home = tmp.join("home");
    std::fs::create_dir_all(&home).unwrap();

    let stderr_file = std::fs::File::create(tmp.join("server.err")).unwrap();
    let child = Command::new(&bin)
        .arg("serve")
        .arg("--home")
        .arg(&home)
        .arg("--socket")
        .arg(&sock)
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .expect("spawn workstation-server");
    let _guard = ServerGuard {
        child,
        dir: tmp.clone(),
    };

    let client = UdsClient::new_with_lifecycle(
        sock.to_string_lossy().to_string(),
        Arc::new(|_| {}),
        Arc::new(|_, _| {}),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !client.is_connected() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(client.is_connected(), "UdsClient failed to connect");

    let manifest =
        workstation_desktop::rpc::fetch_capabilities(client.as_ref(), Duration::from_secs(5))
            .expect("fetch_capabilities should succeed");
    assert_eq!(manifest.schema_version, 1);
    assert_eq!(manifest.protocol_version, 1);
    assert_eq!(manifest.engine, "rust-workstation-server");
    assert!(manifest.has_capability("system"));
    assert!(manifest.has_capability("task"));
    assert!(manifest.has_capability("workflow"));
    assert!(manifest.has_capability("mobile"));
    assert!(manifest.has_capability("gitops"));
    assert!(manifest.supports_method("system.capabilities"));
    assert!(manifest.driver("omp-rpc").is_some());
    assert!(manifest.driver("acp").is_some());

    client.close();
    let _ = std::fs::remove_dir_all(&sock_dir);
}
