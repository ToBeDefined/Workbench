use nsh_core::element::Size;
use nsh_core::prelude::*;
use nsh_engine::{EngineConfig, Root};
use nsh_testing::Headless;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use workstation_desktop::rpc::{RpcTransport, UdsClient, call_typed};
use workstation_desktop::state::{Store, StoreInfra};

const STREAM_FAKE_OMP: &str = r#"#!/usr/bin/env python3
import sys, json, time
def send(o):
    sys.stdout.write(json.dumps(o) + "\n")
    sys.stdout.flush()
send({"type": "ready", "sessionId": "live-sync-fake"})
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
        send({"type": "response", "id": mid, "success": True, "data": {"isSettled": True, "isStreaming": False, "hasPendingAsyncWork": False, "queuedMessageCount": 0}})
    elif t == "prompt":
        send({"type": "response", "id": mid, "success": True})
        send({"type": "agent_start"})
        for i in range(16):
            send({"type": "message_update", "message": {"role": "assistant"}, "assistantMessageEvent": {"type": "text_delta", "delta": f"实时片段{i} "}})
            time.sleep(0.06)
        send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "实时片段流式完成 final"}]}})
        send({"type": "prompt_result", "id": mid, "status": "completed", "sessionSettled": True})
    elif t == "steer":
        send({"type": "response", "id": mid, "success": True})
    elif t == "abort":
        send({"type": "response", "id": mid, "success": True})
        send({"type": "prompt_result", "id": mid, "status": "aborted", "sessionSettled": True})
"#;

struct SrvGuard {
    child: Child,
    base_dir: PathBuf,
    sock_dir: PathBuf,
}

impl Drop for SrvGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.base_dir);
        let _ = std::fs::remove_dir_all(&self.sock_dir);
    }
}

fn workstation_server_bin() -> PathBuf {
    if let Ok(p) = std::env::var("WORKSTATION_SERVER_BIN") {
        let pb = PathBuf::from(p);
        if pb.exists() {
            return pb;
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/target/debug/workstation-server")
}

fn start_server(tag: &str) -> (SrvGuard, String, String) {
    let pid = std::process::id();
    let base = std::env::temp_dir().join(format!("workstation-nsh-live-{tag}-{pid}"));
    let _ = std::fs::remove_dir_all(&base);
    let home = base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let work = base.join("work");
    std::fs::create_dir_all(&work).unwrap();

    let fake = home.join("fake-omp.py");
    std::fs::write(&fake, STREAM_FAKE_OMP).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let sock_dir = PathBuf::from(format!("/tmp/wsnl-{tag}-{pid}"));
    let _ = std::fs::remove_dir_all(&sock_dir);
    std::fs::create_dir_all(&sock_dir).unwrap();
    let sock = sock_dir.join("workstation.sock");

    let stderr_file = std::fs::File::create(home.join("server.err")).unwrap();
    let child = Command::new(workstation_server_bin())
        .arg("serve")
        .arg("--home")
        .arg(&home)
        .arg("--socket")
        .arg(&sock)
        .arg("--omp-bin")
        .arg(&fake)
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .expect("spawn workstation-server");

    let guard = SrvGuard {
        child,
        base_dir: base,
        sock_dir,
    };
    let sock_s = sock.to_string_lossy().to_string();
    let probe = UdsClient::new(
        sock_s.clone(),
        Arc::new(|_| {}),
        Arc::new(|_, _| {}),
        Arc::new(|| {}),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !probe.is_connected() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(probe.is_connected(), "server UDS not ready");
    probe.close();
    (guard, sock_s, work.to_string_lossy().to_string())
}

fn serial_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn infra_slot() -> &'static Mutex<Option<Arc<StoreInfra>>> {
    static SLOT: OnceLock<Mutex<Option<Arc<StoreInfra>>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

#[component]
fn LiveStoreRoot() -> impl IntoElement {
    let sock = std::env::var("WORKSTATION_NSH_LIVE_TEST_SOCK").unwrap();
    let st = Store::new(sock);
    *infra_slot().lock().unwrap() = Some(st.infra.clone());
    st.start_engine_loops();
    workstation_desktop::views::shell::app_shell(st)
}

fn pump_until(app: &mut Headless, budget: Duration, cond: impl Fn(&Headless) -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < budget {
        std::thread::sleep(Duration::from_millis(35));
        app.settle();
        if cond(app) {
            return true;
        }
    }
    cond(app)
}

fn launch_external(sock: &str, params: Value) -> Value {
    let c = UdsClient::new(
        sock.to_string(),
        Arc::new(|_| {}),
        Arc::new(|_, _| {}),
        Arc::new(|| {}),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while !c.is_connected() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(30));
    }
    let v = call_typed(
        c.as_ref(),
        "workstation.launch",
        params,
        Duration::from_secs(10),
    )
    .expect("external launch");
    c.close();
    v
}

#[test]
fn external_client_changes_propagate_via_subscription_under_two_seconds() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let (_guard, sock, work) = start_server("a");
    unsafe {
        std::env::set_var("WORKSTATION_NSH_LIVE_TEST_SOCK", &sock);
    }

    let mut config = EngineConfig::new(Root::of::<LiveStoreRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    let mut app = Headless::start(config).expect("start LiveStoreRoot Headless");
    app.first_render().expect("first render");

    let infra = infra_slot().lock().unwrap().clone().unwrap();
    assert!(
        pump_until(&mut app, Duration::from_secs(8), |_| {
            infra.domain_sub_epoch.load(Ordering::SeqCst) > 0
        }),
        "store connected and subscribed domain events"
    );

    let _ = launch_external(
        &sock,
        json!({
            "goal": "外部客户端实时同步任务ALPHA42",
            "mode": "session",
            "cwd": work,
            "autoStart": false,
        }),
    );

    let t0 = Instant::now();
    let ok = pump_until(&mut app, Duration::from_millis(1900), |a| {
        a.shows("外部客户端实时同步任务ALPHA42")
    });
    assert!(
        ok,
        "NSH UI did NOT show external task within 1.9s (push subscription broken, only fallback poll would fire at 3s)"
    );
    println!(
        "external cross-client UI sync arrived via push in {} ms",
        t0.elapsed().as_millis()
    );
}

#[test]
fn live_text_delta_stream_reaches_bubble_then_clears_on_persisted_message() {
    let _serial = serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let (_guard, sock, work) = start_server("b");
    unsafe {
        std::env::set_var("WORKSTATION_NSH_LIVE_TEST_SOCK", &sock);
    }

    let mut config = EngineConfig::new(Root::of::<LiveStoreRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    let mut app = Headless::start(config).expect("start LiveStoreRoot Headless");
    app.first_render().expect("first render");

    let infra = infra_slot().lock().unwrap().clone().unwrap();
    assert!(pump_until(&mut app, Duration::from_secs(8), |_| infra
        .domain_sub_epoch
        .load(Ordering::SeqCst)
        > 0));

    // Seed selection so live stream subscription exists, then launch a session task via external client with autoStart.
    // select first ready task by launching an initial task and waiting for its turn, or subscribe happens on selected_id set after overview.
    // Instead launch the streaming task directly via external launch: Store's domain events mark dirty & refresh; stream channel subscribes on selected_id auto-pick.
    let r = launch_external(
        &sock,
        json!({
            "goal": "流式输出测试任务",
            "mode": "session",
            "cwd": work,
            "autoStart": false,
        }),
    );
    let tid = r["taskId"].as_str().unwrap().to_string();

    // Select the task in UI so its live stream channel subscription is active.
    assert!(
        pump_until(&mut app, Duration::from_secs(5), |a| a
            .shows("流式输出测试任务")),
        "task row visible"
    );
    app.press("text:流式输出测试任务").expect("select task row");
    assert!(
        pump_until(&mut app, Duration::from_secs(3), |_| {
            infra.stream_sub_keys.lock().unwrap().contains(&format!(
                "{}:{}",
                infra.conn_epoch.load(Ordering::SeqCst),
                tid
            ))
        }),
        "live stream channel subscribed for selected task"
    );

    // Trigger prompt on selected task externally -> fake-omp streams 16 text_deltas over ~1s.
    let c = UdsClient::new(
        sock.clone(),
        Arc::new(|_| {}),
        Arc::new(|_, _| {}),
        Arc::new(|| {}),
    );
    std::thread::sleep(Duration::from_millis(100));
    let _: Value = c
        .call(
            "prompt.submit",
            json!({"taskId": tid, "text": "开始流式输出", "mode": "auto"}),
            Duration::from_secs(10),
        )
        .unwrap();

    let saw_live = pump_until(&mut app, Duration::from_secs(4), |a| {
        a.shows("Agent 正在输出…")
    });
    assert!(
        saw_live,
        "live streaming bubble did NOT appear while text_delta arriving via subscription"
    );

    let finished_cleanly = pump_until(&mut app, Duration::from_secs(10), |a| {
        a.screen()
            .texts()
            .iter()
            .any(|x| x.contains("实时片段流式完成"))
            && !a.shows("Agent 正在输出…")
    });
    assert!(
        finished_cleanly,
        "after agent_message persisted, final text should show and live bubble should clear"
    );
    c.close();
}
