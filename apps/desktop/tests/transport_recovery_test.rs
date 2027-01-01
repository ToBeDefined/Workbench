use nsh_core::element::Size;
use nsh_core::prelude::*;
use nsh_engine::{Clock, EngineConfig, Root};
use nsh_testing::Headless;
use serde_json::{Value, json};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use workstation_desktop::config::DesktopConfig;
use workstation_desktop::dpop::DPoPKey;
use workstation_desktop::rpc::{RpcError, RpcTransport, UdsClient};
use workstation_desktop::state::Store;
use workstation_desktop::theme;
use workstation_desktop::views::shell::app_shell;

struct ServerGuard {
    child: Child,
    dirs: Vec<PathBuf>,
    socks: Vec<PathBuf>,
}

impl Drop for ServerGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for s in &self.socks {
            let _ = std::fs::remove_file(s);
        }
        for d in &self.dirs {
            let _ = std::fs::remove_dir_all(d);
        }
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

fn advance(app: &mut Headless, ms: u64) {
    app.run_for(Duration::from_millis(ms)).ok();
    app.settle();
}

fn screen_contains(app: &Headless, needle: &str) -> bool {
    app.screen().texts().iter().any(|t| t.contains(needle))
}

#[cfg(target_os = "linux")]
fn count_threads_named(prefix: &str) -> usize {
    let Ok(entries) = std::fs::read_dir("/proc/self/task") else {
        return 0;
    };
    let mut count = 0;
    for entry in entries.flatten() {
        if let Ok(comm) = std::fs::read_to_string(entry.path().join("comm"))
            && comm.trim().starts_with(prefix)
        {
            count += 1;
        }
    }
    count
}

fn generate_test_ca_and_server_cert(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let openssl = if Path::new("/opt/homebrew/bin/openssl").is_file() {
        "/opt/homebrew/bin/openssl"
    } else {
        "openssl"
    };

    let ca_cnf = dir.join("ca.cnf");
    let leaf_cnf = dir.join("leaf.cnf");
    let leaf_ext = dir.join("leaf.ext");
    let ca_key = dir.join("ca.key");
    let ca_cert = dir.join("ca.pem");
    let leaf_csr = dir.join("leaf.csr");
    let server_key = dir.join("key.pem");
    let server_cert = dir.join("cert.pem");

    std::fs::write(
        &ca_cnf,
        "[req]\n\
         distinguished_name = req_dn\n\
         x509_extensions = v3_ca\n\
         prompt = no\n\
         \n\
         [req_dn]\n\
         CN = Workstation Test Root CA\n\
         \n\
         [v3_ca]\n\
         basicConstraints = critical,CA:TRUE\n\
         keyUsage = critical,keyCertSign,cRLSign\n\
         subjectKeyIdentifier = hash\n",
    )
    .unwrap();

    std::fs::write(
        &leaf_cnf,
        "[req]\n\
         distinguished_name = req_dn\n\
         prompt = no\n\
         \n\
         [req_dn]\n\
         CN = localhost\n",
    )
    .unwrap();

    std::fs::write(
        &leaf_ext,
        "[v3_leaf]\n\
         basicConstraints = critical,CA:FALSE\n\
         keyUsage = critical,digitalSignature,keyEncipherment\n\
         extendedKeyUsage = serverAuth\n\
         subjectAltName = DNS:localhost,IP:127.0.0.1\n\
         subjectKeyIdentifier = hash\n\
         authorityKeyIdentifier = keyid,issuer\n",
    )
    .unwrap();

    let run = |args: &[&str], label: &str| {
        let out = Command::new(openssl)
            .args(args)
            .output()
            .expect("run openssl");
        assert!(
            out.status.success(),
            "openssl {label} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run(
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            ca_key.to_str().unwrap(),
            "-out",
            ca_cert.to_str().unwrap(),
            "-days",
            "2",
            "-sha256",
            "-config",
            ca_cnf.to_str().unwrap(),
            "-extensions",
            "v3_ca",
        ],
        "CA cert generation",
    );

    run(
        &[
            "req",
            "-new",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            server_key.to_str().unwrap(),
            "-out",
            leaf_csr.to_str().unwrap(),
            "-config",
            leaf_cnf.to_str().unwrap(),
        ],
        "leaf CSR generation",
    );

    run(
        &[
            "x509",
            "-req",
            "-in",
            leaf_csr.to_str().unwrap(),
            "-CA",
            ca_cert.to_str().unwrap(),
            "-CAkey",
            ca_key.to_str().unwrap(),
            "-set_serial",
            "2",
            "-out",
            server_cert.to_str().unwrap(),
            "-days",
            "1",
            "-sha256",
            "-extfile",
            leaf_ext.to_str().unwrap(),
            "-extensions",
            "v3_leaf",
        ],
        "leaf cert signing",
    );

    (ca_cert, server_cert, server_key)
}

fn spawn_wss_server(tag: &str) -> (ServerGuard, PathBuf, u16, PathBuf) {
    let bin = workstation_server_bin();
    assert!(
        bin.exists(),
        "build workstation-server first at {}",
        bin.display()
    );

    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("workstation-nsh-rec-{tag}-{pid}"));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let (ca_cert, cert, key) = generate_test_ca_and_server_cert(&tmp);

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let sock = PathBuf::from(format!("/tmp/wbrec-{tag}-{pid}.sock"));
    let _ = std::fs::remove_file(&sock);

    let stderr_file = std::fs::File::create(tmp.join("server.err")).unwrap();
    let child = Command::new(&bin)
        .arg("serve")
        .arg("--home")
        .arg(tmp.join("home"))
        .arg("--socket")
        .arg(&sock)
        .arg("--wss-bind")
        .arg(format!("127.0.0.1:{port}"))
        .arg("--tls-cert")
        .arg(&cert)
        .arg("--tls-key")
        .arg(&key)
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .expect("spawn workstation-server");

    let guard = ServerGuard {
        child,
        dirs: vec![tmp.clone()],
        socks: vec![sock.clone()],
    };

    let err_path = tmp.join("server.err");
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(stderr_text) = std::fs::read_to_string(&err_path)
            && stderr_text.contains("WORKSTATION_SERVER_READY")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let probe = UdsClient::new(
        sock.to_string_lossy().to_string(),
        Arc::new(|_| {}),
        Arc::new(|_, _| {}),
        Arc::new(|| {}),
    );
    while !probe.is_connected() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        probe.is_connected(),
        "workstation-server UDS not ready: {}",
        std::fs::read_to_string(&err_path).unwrap_or_default()
    );
    assert!(
        std::fs::read_to_string(&err_path)
            .unwrap_or_default()
            .contains("WORKSTATION_SERVER_READY"),
        "workstation-server WSS not ready: {}",
        std::fs::read_to_string(&err_path).unwrap_or_default()
    );
    probe.close();

    (guard, sock, port, ca_cert)
}

struct SpyTransport {
    closed_count: Arc<AtomicUsize>,
}

impl RpcTransport for SpyTransport {
    fn call(&self, _method: &str, _params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        Ok(json!({}))
    }
    fn is_connected(&self) -> bool {
        false
    }
    fn kind_label(&self) -> String {
        "spy".to_string()
    }
    fn endpoint_label(&self) -> String {
        "spy://local".to_string()
    }
    fn close(&self) {
        self.closed_count.fetch_add(1, Ordering::SeqCst);
    }
}

fn env_serial_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

fn spy_closed_counter() -> &'static Arc<AtomicUsize> {
    static COUNT: OnceLock<Arc<AtomicUsize>> = OnceLock::new();
    COUNT.get_or_init(|| Arc::new(AtomicUsize::new(0)))
}

#[component]
fn SwitchTestRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let spy = Arc::new(SpyTransport {
        closed_count: spy_closed_counter().clone(),
    });
    let st = Store::with_transport(spy);
    st.set_tab("settings");

    let st_close = st.clone();
    view()
        .w_full()
        .h_full()
        .flex_col()
        .child(
            nsh_base::button()
                .test_id("btn-test-close-active")
                .on_press(move || {
                    if let Some(tr) = st_close.transport() {
                        tr.close();
                    }
                })
                .child(text("close-active")),
        )
        .child(app_shell(st))
}

#[test]
fn switching_transports_five_times_closes_replaced_clients_and_stops_threads() {
    let _serial = env_serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let tmp_home = std::env::temp_dir().join(format!(
        "workstation-nsh-switch-home-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_home);
    std::fs::create_dir_all(&tmp_home).unwrap();
    let orig_home = std::env::var("HOME").ok();
    let orig_sock = std::env::var("WORKSTATION_CORE_SOCKET").ok();
    unsafe {
        std::env::set_var("HOME", &tmp_home);
        std::env::set_var(
            "WORKSTATION_CORE_SOCKET",
            format!(
                "/tmp/workstation-nsh-switch-none-{}.sock",
                std::process::id()
            ),
        );
    }
    spy_closed_counter().store(0, Ordering::SeqCst);

    #[cfg(target_os = "linux")]
    let (uds_before, wss_before) = (
        count_threads_named("workstation-uds"),
        count_threads_named("workstation-wss"),
    );

    let mut config = EngineConfig::new(Root::of::<SwitchTestRoot>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start Headless");
    app.first_render().expect("first render");
    advance(&mut app, 150);

    // Fill remote URL + token once in Settings.
    app.type_text("id:input-remote-url", "wss://127.0.0.1:1/ws")
        .expect("type remote url");
    app.type_text("id:input-remote-token", "dummy-token")
        .expect("type remote token");
    advance(&mut app, 100);

    // First switch to local UDS must close the initial SpyTransport.
    app.press("id:btn-connect-local")
        .expect("switch to local UDS");
    advance(&mut app, 100);
    assert_eq!(
        spy_closed_counter().load(Ordering::SeqCst),
        1,
        "previous transport must be closed before replacement"
    );

    // Switch between WSS and UDS 5 times via Settings buttons.
    for _ in 0..5 {
        app.press("id:btn-connect-remote")
            .expect("switch to remote WSS");
        advance(&mut app, 80);
        app.press("id:btn-connect-local")
            .expect("switch back to local UDS");
        advance(&mut app, 80);
    }

    // Close the final active transport so all background threads exit cleanly.
    app.press("id:btn-test-close-active")
        .expect("close final active transport");
    advance(&mut app, 100);
    std::thread::sleep(Duration::from_millis(350));

    #[cfg(target_os = "linux")]
    {
        let uds_threads = count_threads_named("workstation-uds");
        let wss_threads = count_threads_named("workstation-wss");
        assert_eq!(
            uds_threads, uds_before,
            "all prior workstation-uds-lifecycle threads must exit after close()"
        );
        assert_eq!(
            wss_threads, wss_before,
            "all prior workstation-wss-actor threads must exit after close()"
        );
    }

    unsafe {
        if let Some(h) = orig_home {
            std::env::set_var("HOME", h);
        }
        match orig_sock {
            Some(s) => std::env::set_var("WORKSTATION_CORE_SOCKET", s),
            None => std::env::remove_var("WORKSTATION_CORE_SOCKET"),
        }
    }
    let _ = std::fs::remove_dir_all(&tmp_home);
}

#[test]
fn disconnected_banner_persists_past_4600ms_toast_and_doctor_and_wss_errors_surface_inline() {
    let _serial = env_serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let (_guard, live_sock, port, cert) = spawn_wss_server("banner-doc-wss");
    let tmp_home =
        std::env::temp_dir().join(format!("workstation-nsh-rec-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_home);
    std::fs::create_dir_all(&tmp_home).unwrap();
    let orig_home = std::env::var("HOME").ok();
    let orig_sock = std::env::var("WORKSTATION_CORE_SOCKET").ok();

    let dead_sock = format!("/tmp/workstation-nsh-stopped-{}.sock", std::process::id());
    unsafe {
        std::env::set_var("HOME", &tmp_home);
        std::env::set_var("WORKSTATION_CORE_SOCKET", &dead_sock);
    }

    let mut config = EngineConfig::new(Root::of::<workstation_desktop::App>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start Headless");
    app.first_render().expect("first render");

    // Advance virtual clock by 6000ms (past the 4600ms toast expiry).
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(20));
        advance(&mut app, 200);
    }

    assert!(
        screen_contains(&app, "未连接到 workstation-server"),
        "disconnected banner must remain visible after 4600ms toast expires; screen: {:?}",
        app.screen().texts()
    );
    assert!(
        screen_contains(&app, &dead_sock),
        "disconnected banner must display socket endpoint; screen: {:?}",
        app.screen().texts()
    );
    assert!(
        screen_contains(&app, "UDS 连接失败"),
        "disconnected banner must show exact UDS socket dial error; screen: {:?}",
        app.screen().texts()
    );
    assert!(
        screen_contains(&app, "workstation-server serve --socket"),
        "disconnected banner must show copyable start command"
    );

    // Click Open Settings from the disconnected banner.
    app.press("id:btn-banner-open-settings")
        .expect("open settings from banner");
    advance(&mut app, 200);
    assert!(
        screen_contains(&app, "Server 连接与作用域"),
        "settings view opened"
    );

    // 1. WSS bad TLS cert -> exact TLS dial error within 10 seconds in Settings and banner.
    // Use 127.0.0.1 directly (matching `--wss-bind 127.0.0.1:{port}` and SAN `IP:127.0.0.1`)
    // to avoid macOS `localhost` resolving IPv6 `::1` first and incurring fallback delay.
    app.type_text("id:input-remote-url", &format!("wss://127.0.0.1:{port}/ws"))
        .expect("type wss url");
    app.type_text("id:input-remote-token", "some-token")
        .expect("type remote token");
    let t0 = Instant::now();
    app.press("id:btn-connect-remote")
        .expect("connect remote without CA");
    let mut saw_tls_err = false;
    while t0.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(40));
        advance(&mut app, 120);
        if screen_contains(&app, "WSS dial failed")
            && screen_contains(&app, "最近连接错误：WSS dial failed")
        {
            saw_tls_err = true;
            break;
        }
    }
    assert!(
        saw_tls_err,
        "exact WSS TLS error must appear in Settings and banner within 10s; screen={:?}",
        app.screen().texts()
    );

    // 2. WSS valid CA + invalid DPoP/bearer token -> exact auth.login error within 10 seconds.
    app.type_text("id:input-remote-ca", &cert.to_string_lossy())
        .expect("type CA path");
    let t1 = Instant::now();
    app.press("id:btn-connect-remote")
        .expect("connect remote with invalid token");
    let mut saw_auth_err = false;
    while t1.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(40));
        advance(&mut app, 120);
        if screen_contains(&app, "WSS auth.login failed")
            && screen_contains(&app, "最近连接错误：WSS auth.login failed")
        {
            saw_auth_err = true;
            break;
        }
    }
    assert!(
        saw_auth_err,
        "exact WSS auth.login error must appear in Settings and banner within 10s; screen={:?}",
        app.screen().texts()
    );

    // 3. Connect to live local workstation-server via Settings and click Run Doctor.
    app.clear("id:input-local-socket").ok();
    app.type_text("id:input-local-socket", &live_sock.to_string_lossy())
        .expect("type live socket path");
    app.press("id:btn-connect-local")
        .expect("connect to live local UDS");
    let mut connected = false;
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(40));
        advance(&mut app, 120);
        if !screen_contains(&app, "未连接到 workstation-server") {
            connected = true;
            break;
        }
    }
    assert!(
        connected,
        "disconnected banner hides once connected to live workstation-server; screen={:?}",
        app.screen().texts()
    );

    app.press("id:btn-run-doctor").expect("press Run Doctor");
    let mut saw_doctor = false;
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(40));
        advance(&mut app, 120);
        if screen_contains(&app, "sqlite_wal")
            && screen_contains(&app, "git")
            && screen_contains(&app, "omp_binary")
            && screen_contains(&app, "socket")
        {
            saw_doctor = true;
            break;
        }
    }
    assert!(
        saw_doctor,
        "Run Doctor must render sqlite_wal, git, omp_binary, and socket checks; screen={:?}",
        app.screen().texts()
    );
    assert!(
        screen_contains(&app, "rust-workstation-server"),
        "Run Doctor must also display system.health engine info"
    );

    unsafe {
        if let Some(h) = orig_home {
            std::env::set_var("HOME", h);
        }
        match orig_sock {
            Some(s) => std::env::set_var("WORKSTATION_CORE_SOCKET", s),
            None => std::env::remove_var("WORKSTATION_CORE_SOCKET"),
        }
    }
    let _ = std::fs::remove_dir_all(&tmp_home);
}

#[test]
fn restart_restores_saved_connection_settings_and_recent_repo_picker() {
    let _serial = env_serial_lock().lock().unwrap_or_else(|e| e.into_inner());
    let tmp_home = std::env::temp_dir().join(format!(
        "workstation-nsh-persist-home-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_home);
    let repo_alpha = tmp_home.join("repo-alpha");
    let repo_beta = tmp_home.join("repo-beta");
    std::fs::create_dir_all(&repo_alpha).unwrap();
    std::fs::create_dir_all(&repo_beta).unwrap();

    let saved_sock = format!("/tmp/workstation-nsh-saved-{}.sock", std::process::id());
    let saved_wss = "wss://saved-host.example.com/ws".to_string();

    let mut cfg = DesktopConfig {
        transport_mode: "uds".to_string(),
        local_socket_path: saved_sock.clone(),
        remote_url: saved_wss.clone(),
        remote_ca_path: "/tmp/saved-ca.pem".to_string(),
        remote_insecure: false,
        recent_repos: Vec::new(),
        dev_diagnostics: false,
    };
    cfg.record_recent_repo(repo_beta.to_str().unwrap());
    cfg.record_recent_repo(repo_alpha.to_str().unwrap());
    cfg.save_to_dir(&tmp_home.join(".workstation")).unwrap();

    let orig_home = std::env::var("HOME").ok();
    let orig_sock = std::env::var("WORKSTATION_CORE_SOCKET").ok();
    unsafe {
        std::env::set_var("HOME", &tmp_home);
        std::env::remove_var("WORKSTATION_CORE_SOCKET");
    }

    // Also verify DPoP key & config live side by side under ~/.workstation/.
    let _ = DPoPKey::load_or_create(&tmp_home.join(".workstation")).unwrap();

    let mut config = EngineConfig::new(Root::of::<workstation_desktop::App>());
    config.viewport = Size::new(px(1440.0), px(900.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start restarted App");
    app.first_render().expect("first render");
    advance(&mut app, 300);

    // Saved socket restored in disconnected banner.
    assert!(
        screen_contains(&app, &saved_sock),
        "restarted app must restore saved socket path; screen={:?}",
        app.screen().texts()
    );

    // Composer shows recent-repository picker chips with repo-alpha and repo-beta.
    app.press("id:btn-new-task").expect("open composer");
    advance(&mut app, 300);
    assert!(
        screen_contains(&app, "repo-alpha"),
        "composer must show persisted recent repo-alpha; screen={:?}",
        app.screen().texts()
    );
    assert!(
        screen_contains(&app, "repo-beta"),
        "composer must show persisted recent repo-beta"
    );
    app.press("id:composer-repo-1")
        .expect("select repo-beta from composer picker");
    advance(&mut app, 150);
    app.press("id:btn-cancel-composer").expect("close composer");
    advance(&mut app, 300);

    // Omnibar quick-dispatch mode also shows recent-repository picker chips.
    app.press("id:btn-omni").expect("open omnibar");
    advance(&mut app, 300);
    app.press("id:btn-omni-switch-dispatch")
        .expect("enter quick dispatch mode");
    advance(&mut app, 150);
    assert!(
        screen_contains(&app, "repo-alpha") && screen_contains(&app, "repo-beta"),
        "omnibar must show persisted recent repo chips; screen={:?}",
        app.screen().texts()
    );
    app.press("id:btn-cancel-omni").expect("close omnibar");
    advance(&mut app, 200);

    // Verify saved WSS URL is restored in config file (and no bearer token was written to disk).
    let raw_cfg =
        std::fs::read_to_string(tmp_home.join(".workstation/desktop-config.json")).unwrap();
    assert!(raw_cfg.contains(&saved_wss));
    assert!(!raw_cfg.contains("remoteToken"));

    unsafe {
        if let Some(h) = orig_home {
            std::env::set_var("HOME", h);
        }
        match orig_sock {
            Some(s) => std::env::set_var("WORKSTATION_CORE_SOCKET", s),
            None => std::env::remove_var("WORKSTATION_CORE_SOCKET"),
        }
    }
    let _ = std::fs::remove_dir_all(&tmp_home);
}

struct DisconnectedOverviewTransport {
    delay: Duration,
}

impl RpcTransport for DisconnectedOverviewTransport {
    fn call(&self, method: &str, _params: Value, _timeout: Duration) -> Result<Value, RpcError> {
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        Err(RpcError::new(
            "BRIDGE_UNAVAILABLE",
            format!("{method}: WSS 尚未连接或正在重连"),
        ))
    }
    fn is_connected(&self) -> bool {
        false
    }
    fn kind_label(&self) -> String {
        "远程 WSS".to_string()
    }
    fn endpoint_label(&self) -> String {
        "wss://127.0.0.1:9999/ws".to_string()
    }
    fn close(&self) {}
}

type RecoveryStoreAction = Box<dyn FnOnce(&Store) + Send + 'static>;

fn recovery_action_slot() -> &'static std::sync::Mutex<Option<RecoveryStoreAction>> {
    static SLOT: OnceLock<std::sync::Mutex<Option<RecoveryStoreAction>>> = OnceLock::new();
    SLOT.get_or_init(|| std::sync::Mutex::new(None))
}

#[component]
fn OverviewErrorRaceRoot() -> impl IntoElement {
    theme::apply_active_theme();
    let tr = Arc::new(DisconnectedOverviewTransport {
        delay: Duration::from_millis(80),
    });
    let st = Store::with_transport(tr);
    let st_act = st.clone();
    view().w_full().h_full().child(
        nsh_base::button()
            .test_id("btn-rec-action")
            .on_press(move || {
                if let Some(act) = recovery_action_slot().lock().unwrap().take() {
                    act(&st_act);
                }
            })
            .child(text("run")),
    )
}

fn run_on_rec(app: &mut Headless, f: impl FnOnce(&Store) + Send + 'static) {
    *recovery_action_slot().lock().unwrap() = Some(Box::new(f));
    app.press("id:btn-rec-action").expect("press rec action");
    app.settle();
}

#[test]
fn overview_disconnect_rpc_error_does_not_clobber_specific_transport_failure() {
    let mut config = EngineConfig::new(Root::of::<OverviewErrorRaceRoot>());
    config.viewport = Size::new(px(800.0), px(600.0));
    config.clock = Clock::manual(SystemTime::now());
    let mut app = Headless::start(config).expect("start OverviewErrorRaceRoot");
    app.first_render().expect("first render");

    let specific_err =
        "WSS dial failed: IO error: invalid peer certificate: UnknownIssuer".to_string();

    // 1. Deliver ConnectionEvent::Failed for the current generation, then trigger refresh_overview
    //    which fails with generic BRIDGE_UNAVAILABLE ("workstation.overview: WSS 尚未连接或正在重连").
    let specific_clone = specific_err.clone();
    run_on_rec(&mut app, move |st| {
        let current_gen = st.infra.transport_gen.load(Ordering::SeqCst);
        st.conn_mode.set("wss".to_string());
        st.infra
            .tagged_push_tx
            .send((
                current_gen,
                "workstation_nsh_lifecycle".to_string(),
                json!({"kind": "failed", "error": specific_clone}),
            ))
            .unwrap();
        st.tick_pushes();
        assert_eq!(st.last_conn_error.get(), specific_clone);
        st.refresh_overview();
    });

    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(30));
        advance(&mut app, 60);
    }

    let expected = specific_err.clone();
    run_on_rec(&mut app, move |st| {
        assert_eq!(
            st.last_conn_error.get(),
            expected,
            "generic workstation.overview disconnect error must not overwrite ConnectionEvent::Failed"
        );
    });

    // 2. Start refresh_overview on current generation, then advance transport_gen and mark connected
    //    before the RPC completes; the stale-generation RPC failure must be ignored.
    run_on_rec(&mut app, |st| {
        st.refresh_overview();
        st.infra.transport_gen.fetch_add(1, Ordering::SeqCst);
        st.connected.set(true);
        st.last_conn_error.set(String::new());
    });

    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(30));
        advance(&mut app, 60);
    }

    run_on_rec(&mut app, |st| {
        assert!(
            st.connected.get(),
            "stale-generation overview RPC failure must not flip connected to false"
        );
        assert!(
            st.last_conn_error.get().is_empty(),
            "stale-generation overview RPC failure must not write last_conn_error"
        );
    });
}
