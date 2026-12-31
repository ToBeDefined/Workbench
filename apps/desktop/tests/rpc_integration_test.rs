use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use workstation_desktop::rpc::{RpcTransport, UdsClient, call_typed};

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

    // Create UDS client BEFORE server starts -> exercises reconnect lifecycle.
    let statuses = Arc::new(std::sync::Mutex::new(Vec::new()));
    let statuses_cb = statuses.clone();
    let client = UdsClient::new(
        sock.to_string_lossy().to_string(),
        Arc::new(move |c| statuses_cb.lock().unwrap().push(c)),
        Arc::new(|_, _| {}),
        Arc::new(|| {}),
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
            "cwd": home.to_string_lossy(),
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
