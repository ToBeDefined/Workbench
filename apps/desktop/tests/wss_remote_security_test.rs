use hmac::{Hmac, Mac};
use serde_json::json;
use sha1::Sha1;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use workstation_desktop::dpop::DPoPKey;
use workstation_desktop::rpc::{RpcTransport, UdsClient, WsClient};

struct Guard {
    child: Child,
    dirs: Vec<PathBuf>,
    socks: Vec<PathBuf>,
}

impl Drop for Guard {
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

fn compute_totp(secret_hex: &str) -> String {
    let secret = hex::decode(secret_hex).unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 30;
    let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(&secret).unwrap();
    mac.update(&now.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let o = (digest[19] & 0x0f) as usize;
    let bin = ((u32::from(digest[o]) & 0x7f) << 24)
        | (u32::from(digest[o + 1]) << 16)
        | (u32::from(digest[o + 2]) << 8)
        | u32::from(digest[o + 3]);
    format!("{:06}", bin % 1_000_000)
}

fn mint_token(sock: &str, scopes: &[&str], dpop: &DPoPKey) -> String {
    let c = UdsClient::new(sock, Arc::new(|_| {}), Arc::new(|_, _| {}), Arc::new(|| {}));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !c.is_connected() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(40));
    }
    let v = c
        .call(
            "auth.createToken",
            json!({
                "principalId": "nsh-wss-test",
                "scopes": scopes,
                "ttlMs": 600_000,
                "jwk": dpop.public_jwk_value(),
            }),
            Duration::from_secs(8),
        )
        .expect("mint token over local UDS");
    c.close();
    v["token"].as_str().unwrap().to_string()
}

fn wait_connected(tr: &dyn RpcTransport, secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if tr.is_connected() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    tr.is_connected()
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

#[test]
fn wss_tls_dpop_scopes_and_totp_step_up_security() {
    let bin = workstation_server_bin();
    assert!(bin.exists(), "build workstation-server first");

    let pid = std::process::id();
    let tmp = std::env::temp_dir().join(format!("workstation-nsh-wss-it-{pid}"));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let (ca_cert, cert, key) = generate_test_ca_and_server_cert(&tmp);

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let sock = PathBuf::from(format!("/tmp/wsnws-{pid}.sock"));
    let _ = std::fs::remove_file(&sock);
    let totp_secret_hex = "00112233445566778899aabbccddeeff00112233";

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
        .arg("--totp-secret-hex")
        .arg(totp_secret_hex)
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .expect("spawn wss workstation-server");

    let _guard = Guard {
        child,
        dirs: vec![tmp.clone()],
        socks: vec![sock.clone()],
    };

    // Wait for server readiness via UDS health + TCP listener.
    let local_uds = UdsClient::new(
        sock.to_string_lossy().to_string(),
        Arc::new(|_| {}),
        Arc::new(|_, _| {}),
        Arc::new(|| {}),
    );
    assert!(
        wait_connected(local_uds.as_ref(), 10),
        "local UDS not ready: {}",
        std::fs::read_to_string(tmp.join("server.err")).unwrap_or_default()
    );

    let ca_pem = std::fs::read(&ca_cert).unwrap();
    let key_a = Arc::new(DPoPKey::from_seed([42u8; 32]));
    let operator_token = mint_token(
        &sock.to_string_lossy(),
        &["task:read", "gate:read", "task:submit", "gate:resolve"],
        &key_a,
    );

    // 1. Strict TLS without custom CA must reject self-signed server cert.
    let strict_ws = WsClient::new(
        &format!("wss://localhost:{port}/workstation"),
        &operator_token,
        key_a.clone(),
        None,
        false,
        Arc::new(|_| {}),
        Arc::new(|_, _| {}),
        Arc::new(|| {}),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(900));
    assert!(
        !strict_ws.is_connected(),
        "WSS without CA trust must reject self-signed cert"
    );
    strict_ws.close();

    // 2. Correct custom CA + matching DPoP key -> connects and calls RPC.
    let ws_pushes: Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let ws_pushes_cb = ws_pushes.clone();
    let ws = WsClient::new(
        &format!("wss://localhost:{port}/workstation"),
        &operator_token,
        key_a.clone(),
        Some(ca_pem.clone()),
        false,
        Arc::new(|_| {}),
        Arc::new(move |ch, data| ws_pushes_cb.lock().unwrap().push((ch, data))),
        Arc::new(|| {}),
    )
    .unwrap();
    assert!(
        wait_connected(ws.as_ref(), 10),
        "WSS with correct CA and DPoP key failed to connect"
    );
    let ov = ws
        .call(
            "workstation.overview",
            json!({"limit": 10}),
            Duration::from_secs(8),
        )
        .expect("overview over WSS");
    assert!(ov.get("missions").is_some());
    assert!(ws.scopes().contains(&"task:read".to_string()));

    // 2b. Authenticated WSS client with read scope can register bridge.subscribe & live.subscribe
    //     and receive live workstation_domain_events + workstation_hub_push (with _topic).
    let sub_ev = ws
        .call(
            "bridge.subscribe",
            json!({
                "channel": "workstation_domain_events",
                "subscriptionId": "wss_ev_1",
                "method": "events.subscribe",
                "params": {"channel": "workstation_domain_events"},
                "afterSeq": 0,
            }),
            Duration::from_secs(8),
        )
        .expect("bridge.subscribe over WSS");
    assert_eq!(sub_ev["subscribed"], true);
    let sub_hub = ws
        .call(
            "live.subscribe",
            json!({"channel": "workstation_hub_push", "topic": "*"}),
            Duration::from_secs(8),
        )
        .expect("live.subscribe over WSS");
    assert_eq!(sub_hub["subscribed"], true);

    let launched = local_uds
        .call(
            "workstation.launch",
            json!({
                "goal": "WSS live push verification task",
                "mode": "session",
                "cwd": tmp.to_string_lossy(),
                "autoStart": false,
            }),
            Duration::from_secs(8),
        )
        .expect("launch via local UDS");
    let tid = launched["taskId"].as_str().unwrap().to_string();
    let _ = local_uds
        .call(
            "task.cancel",
            json!({"taskId": tid}),
            Duration::from_secs(8),
        )
        .expect("cancel via local UDS");

    let mut wss_saw_ev = false;
    let mut wss_saw_hub_topic = false;
    let push_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < push_deadline {
        {
            let g = ws_pushes.lock().unwrap();
            for (ch, data) in g.iter() {
                if ch == "workstation_domain_events"
                    && data.get("seq").and_then(|v| v.as_i64()).is_some()
                {
                    wss_saw_ev = true;
                }
                if ch == "workstation_hub_push"
                    && data.get("_topic") == Some(&json!("overview"))
                    && data.get("reason") == Some(&json!("task_cancelled"))
                {
                    wss_saw_hub_topic = true;
                }
            }
        }
        if wss_saw_ev && wss_saw_hub_topic {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        wss_saw_ev,
        "WSS client must receive live workstation_domain_events"
    );
    assert!(
        wss_saw_hub_topic,
        "WSS client must receive live workstation_hub_push with _topic attached"
    );

    // 2c. Remote WSS token lacking read scope (gate:resolve only) must be rejected on live.subscribe.
    let gate_only_token = mint_token(&sock.to_string_lossy(), &["gate:resolve"], &key_a);
    let gate_ws = WsClient::new(
        &format!("wss://localhost:{port}/workstation"),
        &gate_only_token,
        key_a.clone(),
        Some(ca_pem.clone()),
        false,
        Arc::new(|_| {}),
        Arc::new(|_, _| {}),
        Arc::new(|| {}),
    )
    .unwrap();
    assert!(
        wait_connected(gate_ws.as_ref(), 10),
        "gate-only WSS failed to connect"
    );
    let live_denied = gate_ws.call(
        "live.subscribe",
        json!({"channel": "workstation_hub_push", "topic": "*"}),
        Duration::from_secs(8),
    );
    assert!(
        live_denied.is_err(),
        "remote WSS token without read scope must be denied live.subscribe"
    );
    gate_ws.close();

    // 3. Stolen token replayed from another device key (wrong DPoP JWK) is rejected.
    let attacker_key = Arc::new(DPoPKey::from_seed([99u8; 32]));
    let stolen = WsClient::new(
        &format!("wss://localhost:{port}/workstation"),
        &operator_token,
        attacker_key,
        Some(ca_pem.clone()),
        false,
        Arc::new(|_| {}),
        Arc::new(|_, _| {}),
        Arc::new(|| {}),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    assert!(
        !stolen.is_connected(),
        "DPoP-bound token must reject mismatched device key"
    );
    stolen.close();

    // 4. Read-only scope token cannot launch tasks remotely.
    let ro_token = mint_token(&sock.to_string_lossy(), &["task:read"], &key_a);
    let ro_ws = WsClient::new(
        &format!("wss://localhost:{port}/workstation"),
        &ro_token,
        key_a.clone(),
        Some(ca_pem.clone()),
        false,
        Arc::new(|_| {}),
        Arc::new(|_, _| {}),
        Arc::new(|| {}),
    )
    .unwrap();
    assert!(
        wait_connected(ro_ws.as_ref(), 10),
        "read-only WSS failed to connect"
    );
    let launch_err = ro_ws.call(
        "workstation.launch",
        json!({"goal": "should be denied"}),
        Duration::from_secs(8),
    );
    assert!(
        launch_err.is_err(),
        "read-only token must be denied workstation.launch"
    );
    ro_ws.close();

    // 5. TOTP step-up: wrong code rejected, valid RFC6238 code elevates and re-auths in place.
    let bad = ws.step_up("000000", key_a.public_jwk_value());
    assert!(bad.is_err(), "wrong TOTP code must be rejected");

    let good_code = compute_totp(totp_secret_hex);
    let elevated = ws
        .step_up(&good_code, key_a.public_jwk_value())
        .expect("valid TOTP step-up must succeed");
    assert!(
        elevated.iter().any(|s| s.contains("elevated")),
        "elevated scopes should contain gate:resolve:elevated, got {elevated:?}"
    );

    ws.close();
    local_uds.close();
}
