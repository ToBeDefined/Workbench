use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message as WsMsg;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::start_server;
use workstation_server::{ServerConfig, types::*};

fn find_real_omp() -> Option<String> {
    if let Ok(home) = std::env::var("HOME") {
        let p = format!("{}/Library/Application Support/Tern/omp/bin/omp", home);
        if std::path::Path::new(&p).is_file() {
            return Some(p);
        }
    }
    std::env::var("PATH").ok().and_then(|pe| {
        pe.split(':')
            .map(|d| std::path::Path::new(d).join("omp"))
            .find(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned())
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_omp_local_slash_prompt_completes_without_model_via_supervisor() {
    let Some(omp) = find_real_omp() else {
        eprintln!("real omp binary not installed; skipping live handshake test");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let sock = std::env::temp_dir().join(format!("wslive-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        omp_bin: Some(omp),
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc = RpcPipe::connect(&sock).await.unwrap();

    let t0 = Instant::now();
    let l = rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "/dirs", // built-in local command: PromptAck.agentInvoked=false and NO prompt_result follows; zero LLM calls
                "cwd": repo.to_string_lossy(),
                "isolationMode": "in-place",
                "autonomyProfile": "A2",
                "verifyCommands": ["true"],
                "mode": "autonomy",
                "autoStart": true
            }),
            10_000,
        )
        .await
        .unwrap();
    let tid = l["taskId"].as_str().unwrap().to_string();

    let mut final_status = String::new();
    let mut last_m = Value::Null;
    while t0.elapsed() < Duration::from_secs(45) {
        let m = rpc
            .request("workstation.mission", json!({ "taskId": tid }), 5_000)
            .await
            .unwrap();
        last_m = m.clone();
        let st = m
            .get("task")
            .and_then(|t| t.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if st == "done" || st == "failed" || st == "stagnated" || st == "cancelled" {
            final_status = st.to_string();
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let elapsed = t0.elapsed().as_secs_f64();
    assert_eq!(
        final_status, "done",
        "real omp /dirs task must complete via local PromptAck TurnSettled + independent verify; status={} last={}",
        final_status, last_m
    );
    assert!(
        elapsed < 30.0,
        "must settle locally within seconds, not hang until prompt timeout (took {}s)",
        elapsed
    );

    // Startup setWidget (autoresearch) and notify from real omp must NOT have created any Gate
    let gates = rpc
        .request("gate.list", json!({ "taskId": tid }), 5_000)
        .await
        .unwrap();
    assert_eq!(
        gates["gates"].as_array().map(|a| a.len()).unwrap_or(0),
        0,
        "startup fire-and-forget setWidget/notify must not create Gates: {}",
        gates
    );

    // command_output frame text must be captured as an agent_message event
    let cnt: i64 = handle.state.store.db.run(|conn| -> anyhow::Result<i64> {
        Ok(conn.query_row("SELECT COUNT(*) FROM events WHERE kind='agent_message' AND payload_json LIKE '%Workspace directories%'", [], |r| r.get(0))?)
    }).await.unwrap();
    assert!(
        cnt >= 1,
        "command_output text from /dirs should be recorded in agent_message events"
    );

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

fn make_dpop(sk: &SigningKey, method: &str, htu: &str, jti: &str) -> String {
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let jwk =
        json!({ "kty": "OKP", "crv": "Ed25519", "x": b64.encode(sk.verifying_key().to_bytes()) });
    let hdr =
        serde_json::to_vec(&json!({ "alg": "EdDSA", "typ": "dpop+jwt", "jwk": jwk })).unwrap();
    let pay = serde_json::to_vec(
        &json!({ "jti": jti, "htm": method, "htu": htu, "iat": now_ms() / 1000 }),
    )
    .unwrap();
    let signing = format!("{}.{}", b64.encode(hdr), b64.encode(pay));
    let sig = sk.sign(signing.as_bytes());
    format!("{}.{}", signing, b64.encode(sig.to_bytes()))
}

async fn ws_recv_id(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    >,
    want_id: &str,
) -> Value {
    for _ in 0..50 {
        let res = tokio::time::timeout(Duration::from_secs(3), ws.next()).await;
        if let Ok(Some(Ok(WsMsg::Text(t)))) = res {
            if let Ok(v) = serde_json::from_str::<Value>(&t)
                && v.get("id").and_then(Value::as_str) == Some(want_id)
            {
                return v;
            }
        } else {
            break;
        }
    }
    Value::Null
}

fn generate_test_ca_and_server_cert(
    dir: &std::path::Path,
) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let openssl = if std::path::Path::new("/opt/homebrew/bin/openssl").is_file() {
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
        let out = std::process::Command::new(openssl)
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_wss_tls_encrypted_remote_with_dpop_and_scope() {
    let tmp = tempfile::tempdir().unwrap();
    let (ca_cert, cert, key) = generate_test_ca_and_server_cert(tmp.path());

    let sock = std::env::temp_dir().join(format!("wstls-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        wss_bind: Some("127.0.0.1:0".into()),
        wss_plain_loopback: false, // plaintext WS forbidden; TLS must still work
        tls_cert: Some(cert.clone()),
        tls_key: Some(key.clone()),
        ..Default::default()
    })
    .await
    .unwrap();
    let addr = handle.local_addr.lock().unwrap().unwrap();
    let local = RpcPipe::connect(&sock).await.unwrap();

    // 1) Plaintext ws:// client must fail against the TLS listener
    let plain_attempt = tokio::time::timeout(
        Duration::from_secs(3),
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}/workstation", addr.port())),
    )
    .await;
    assert!(
        plain_attempt.is_err() || plain_attempt.unwrap().is_err(),
        "plaintext WS must not establish against TLS-only listener"
    );

    // 2) Real TLS wss:// client trusting only our test root CA
    let mut roots = rustls::RootCertStore::empty();
    let ca_bytes = std::fs::read(&ca_cert).unwrap();
    for c in rustls_pemfile::certs(&mut &ca_bytes[..])
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
    {
        roots.add(c).unwrap();
    }
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let client_cfg = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(std::sync::Arc::new(client_cfg));
    let server_name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
    let tcp = tokio::net::TcpStream::connect(format!("127.0.0.1:{}", addr.port()))
        .await
        .unwrap();
    let tls = connector
        .connect(server_name, tcp)
        .await
        .expect("TLS handshake succeeds");
    let (mut ws, _) = tokio_tungstenite::client_async(
        format!("wss://localhost:{}/workstation", addr.port()),
        tls,
    )
    .await
    .expect("WSS upgrade succeeds");

    // Unauthenticated call rejected over TLS too
    ws.send(WsMsg::Text(
        json!({ "id": "pre", "method": "workstation.overview", "params": {} })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let pre = ws_recv_id(&mut ws, "pre").await;
    assert_eq!(pre["error"]["code"], "UNAUTHENTICATED");

    // Mint JWK-bound read-only token via local UDS
    let sk = SigningKey::from_bytes(&[21u8; 32]);
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let jwk =
        json!({ "kty": "OKP", "crv": "Ed25519", "x": b64.encode(sk.verifying_key().to_bytes()) });
    let minted = local.request("auth.createToken", json!({
        "principalId": "tls-remote", "scopes": ["task:read", "gate:resolve"], "ttlMs": 600_000, "jwk": jwk
    }), 5_000).await.unwrap();
    let token = minted["token"].as_str().unwrap().to_string();

    let expected_htu = format!("https://localhost:{}/workstation", addr.port());
    let proof = make_dpop(&sk, "WS", &expected_htu, "jti_tls_login_1");
    ws.send(WsMsg::Text(json!({ "id": "login", "method": "auth.login", "params": { "token": token, "dpop": proof, "htu": expected_htu } }).to_string().into())).await.unwrap();
    let lr = ws_recv_id(&mut ws, "login").await;
    assert_eq!(
        lr["result"]["ok"], true,
        "DPoP login over wss:// must succeed: {}",
        lr
    );

    ws.send(WsMsg::Text(
        json!({ "id": "ov", "method": "workstation.overview", "params": {} })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert!(ws_recv_id(&mut ws, "ov").await.get("result").is_some());

    ws.send(WsMsg::Text(
        json!({ "id": "ln", "method": "workstation.launch", "params": { "goal": "x" } })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(
        ws_recv_id(&mut ws, "ln").await["error"]["code"],
        "POLICY_DENIED"
    );

    ws.send(WsMsg::Text(
        json!({ "id": "mint", "method": "auth.createToken", "params": { "scopes": ["*"] } })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(
        ws_recv_id(&mut ws, "mint").await["error"]["reasonCode"],
        "local_only"
    );

    // High-risk gate over wss requires step-up elevation
    let (g, _) = handle
        .state
        .store
        .create_gate(
            None,
            "permission",
            "push",
            "push",
            "high",
            &json!({"cmd":"git push"}),
            vec![GateChoice {
                id: "allow_once".into(),
                label: "ok".into(),
                rule_prefixes: Vec::new(),
            }],
            Some("allow_once".into()),
            json!({}),
            None,
        )
        .await
        .unwrap();
    ws.send(WsMsg::Text(json!({ "id": "gr", "method": "gate.resolve", "params": { "gateId": g.id, "choice": "allow_once" } }).to_string().into())).await.unwrap();
    assert_eq!(
        ws_recv_id(&mut ws, "gr").await["error"]["reasonCode"],
        "step_up_required"
    );

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

const FAKE_OMP_REAL_WIRE_PY: &str = r##"#!/usr/bin/env python3
import sys, json, os, select, time

cwd = sys.argv[sys.argv.index("--cwd") + 1] if "--cwd" in sys.argv else os.getcwd()
out_path = os.path.join(cwd, "outcome.json")
write_ok_path = os.path.join(cwd, "result.txt")

noisy_ids = {"w_autoresearch", "n_startup"}
noisy_reply_count = 0
buf = bytearray()

def send(o):
    sys.stdout.write(json.dumps(o, ensure_ascii=False) + "\n")
    sys.stdout.flush()

def fill_line(timeout):
    while True:
        idx = buf.find(b"\n")
        if idx >= 0:
            line = bytes(buf[:idx])
            del buf[:idx + 1]
            return line
        r, _, _ = select.select([0], [], [], timeout) if timeout is not None else select.select([0], [], [])
        if not r:
            raise TimeoutError("stdin timeout")
        chunk = os.read(0, 65536)
        if not chunk:
            raise EOFError("eof")
        buf.extend(chunk)

def read_msg(timeout=10):
    global noisy_reply_count
    m = json.loads(fill_line(timeout))
    if m.get("type") == "extension_ui_response" and m.get("id") in noisy_ids:
        noisy_reply_count += 1
    return m

def handle_server_cmd(m):
    t = m.get("type")
    mid = m.get("id")
    if t == "negotiate_protocol":
        send({"type": "response", "id": mid, "command": t, "success": True, "data": {"protocolVersion": 2}})
    elif t == "get_state":
        send({"type": "response", "id": mid, "command": t, "success": True, "data": {"sessionId": "fake-real-session", "isStreaming": False, "isSettled": True, "isCompacting": False, "hasPendingAsyncWork": False, "queuedMessageCount": 0}})
    elif t == "abort":
        send({"type": "response", "id": mid, "command": t, "success": True})

def next_ui_response(target_id, timeout=10):
    deadline = time.time() + timeout
    while time.time() < deadline:
        m = read_msg(max(0.1, deadline - time.time()))
        if m.get("type") == "extension_ui_response" and m.get("id") == target_id:
            return m
        handle_server_cmd(m)
    raise TimeoutError("no ui response for " + target_id)

send({"type": "ready", "protocolVersion": 1, "supportedProtocolVersions": [1, 2], "maxFrameBytes": 1048576, "maxReassembledFrameBytes": 67108864, "supportsBashExcludeFromContext": True})

while True:
    try:
        m = read_msg(None)
    except (EOFError, BrokenPipeError):
        break
    t = m.get("type")
    mid = m.get("id")
    if t == "negotiate_protocol":
        # Emit startup fire-and-forget UI noise just like real omp 19.8.16 (autoresearch widget + commands update)
        send({"type": "extension_ui_request", "id": "w_autoresearch", "method": "setWidget", "widgetKey": "autoresearch"})
        send({"type": "extension_ui_request", "id": "n_startup", "method": "notify", "message": "extension ready", "notifyType": "info"})
        send({"type": "available_commands_update", "commands": []})
        send({"type": "response", "id": mid, "command": t, "success": True, "data": {"protocolVersion": 2}})
    elif t == "get_state":
        handle_server_cmd(m)
    elif t == "prompt":
        send({"type": "response", "id": mid, "command": "prompt", "success": True, "data": {"agentInvoked": True}})

        # 1. Real approval select (English options, approval: true, NO command field, command embedded in title)
        send({"type": "extension_ui_request", "id": "u_push", "method": "select", "approval": True, "toolCallId": "tc1",
              "title": "Bash: git push origin main", "options": ["Approve Once", "Approve for session", "Deny"]})
        r1 = next_ui_response("u_push")
        push_val = r1.get("value")

        # 2. Non-permission select with Chinese design choices (no approval field)
        send({"type": "extension_ui_request", "id": "u_sel", "method": "select", "title": "选择实现方案", "options": ["方案甲", "方案乙"]})
        r2 = next_ui_response("u_sel")
        sel_val = r2.get("value")

        # 3. input dialog -> needs {value: string} back
        send({"type": "extension_ui_request", "id": "u_inp", "method": "input", "title": "请输入目标分支", "placeholder": "main"})
        r3 = next_ui_response("u_inp")
        inp_val = r3.get("value")

        # 4. form dialog (HTML) -> auto-cancelled without Gate
        send({"type": "extension_ui_request", "id": "u_form", "method": "form", "title": "HTML 表单", "html": "<form><input name='x'></form>"})
        r4 = next_ui_response("u_form")
        form_cancelled = bool(r4.get("cancelled"))

        # 5. Permission dialog that omp cancels on its own (simulating omp timeout/signal abort sending method=cancel)
        send({"type": "extension_ui_request", "id": "u_cancelled", "method": "select", "approval": True, "toolCallId": "tc5",
              "title": "Bash: rm -rf /protected-root", "options": ["Approve Once", "Deny"], "timeout": 60000})
        time.sleep(0.6)  # allow supervisor to open Gate
        send({"type": "extension_ui_request", "id": "u_cancel_evt", "method": "cancel", "targetId": "u_cancelled"})

        # For 0.8s, assert server sends NO extension_ui_response for u_cancelled, w_autoresearch, or n_startup
        no_reply_after_cancel = True
        end_wait = time.time() + 0.8
        while time.time() < end_wait:
            try:
                mm = read_msg(max(0.05, end_wait - time.time()))
            except TimeoutError:
                break
            if mm.get("type") == "extension_ui_response" and mm.get("id") == "u_cancelled":
                no_reply_after_cancel = False
            handle_server_cmd(mm)

        with open(write_ok_path, "w") as f:
            f.write("42\n")
        with open(out_path, "w") as f:
            json.dump({
                "pushValue": push_val, "selectValue": sel_val, "inputValue": inp_val,
                "formCancelled": form_cancelled, "noReplyAfterCancel": no_reply_after_cancel,
                "noisyReplyCount": noisy_reply_count
            }, f, ensure_ascii=False)
        send({"type": "prompt_result", "id": mid, "agentInvoked": True, "status": "completed", "sessionSettled": True})
    elif t == "abort":
        handle_server_cmd(m)
"##;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn omp_real_wire_shape_ui_lifecycle_and_cancel_semantics() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = std::env::temp_dir().join(format!("wsuiw-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let omp = tmp.path().join("fake-omp-wire.py");
    std::fs::write(&omp, FAKE_OMP_REAL_WIRE_PY).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&omp, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        omp_bin: Some(omp.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .await
    .unwrap();
    let rpc = RpcPipe::connect(&sock).await.unwrap();

    let l = rpc
        .request(
            "workstation.launch",
            json!({
                "goal": "wire test", "cwd": repo.to_string_lossy(), "isolationMode": "in-place",
                "autonomyProfile": "A2", "verifyCommands": ["test \"$(cat result.txt)\" = \"42\""],
                "mode": "autonomy", "autoStart": true
            }),
            10_000,
        )
        .await
        .unwrap();
    let tid = l["taskId"].as_str().unwrap().to_string();

    let mut resolved: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut final_status = String::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let gl = rpc
            .request("gate.list", json!({ "taskId": tid }), 5_000)
            .await
            .unwrap();
        for g in gl["gates"].as_array().cloned().unwrap_or_default() {
            let gid = g["id"].as_str().unwrap_or("").to_string();
            if g.get("status").and_then(Value::as_str) != Some("open") || resolved.contains(&gid) {
                continue;
            }
            let title = g
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let params: Option<Value> = match title.as_str() {
                t if t.contains("git push") => Some(json!({ "choice": "allow_once" })),
                t if t.contains("选择实现方案") => Some(json!({ "choice": "方案乙" })),
                t if t.contains("请输入目标分支") => {
                    Some(json!({ "choice": "submit", "inputText": "feature/real-omp" }))
                }
                _ => None, // intentionally leave rm -rf gate open so omp's own cancel must close it
            };
            if let Some(mut p) = params {
                p.as_object_mut()
                    .unwrap()
                    .insert("gateId".into(), json!(gid));
                p.as_object_mut().unwrap().insert(
                    "actionDigest".into(),
                    g.get("actionDigest").cloned().unwrap_or(Value::Null),
                );
                p.as_object_mut().unwrap().insert(
                    "expectedRevision".into(),
                    g.get("revision").cloned().unwrap_or(json!(0)),
                );
                rpc.request("gate.resolve", p, 5_000).await.unwrap();
                resolved.insert(gid);
            }
        }
        let m = rpc
            .request("workstation.mission", json!({ "taskId": tid }), 5_000)
            .await
            .unwrap();
        let st = m
            .get("task")
            .and_then(|t| t.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if st == "done" || st == "failed" {
            final_status = st.to_string();
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }

    assert_eq!(
        final_status, "done",
        "task must complete to done; resolved gates={:?}",
        resolved
    );
    let raw = std::fs::read_to_string(repo.join("outcome.json")).expect("outcome.json written");
    let v: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        v["pushValue"], "Approve Once",
        "permission select approval must return real English option label: {}",
        raw
    );
    assert_eq!(
        v["selectValue"], "方案乙",
        "non-permission select must return exact chosen option string: {}",
        raw
    );
    assert_eq!(
        v["inputValue"], "feature/real-omp",
        "input dialog must return inputText from gate.resolve as value: {}",
        raw
    );
    assert_eq!(
        v["formCancelled"], true,
        "HTML form must be cleanly cancelled without WebView: {}",
        raw
    );
    assert_eq!(
        v["noReplyAfterCancel"], true,
        "must not send extension_ui_response after omp cancels dialog: {}",
        raw
    );
    assert_eq!(
        v["noisyReplyCount"], 0,
        "must never reply to fire-and-forget setWidget/notify: {}",
        raw
    );

    // Gate accounting: exactly 4 Gates created (u_push, u_sel, u_inp, u_cancelled), 0 ask_user gates, u_cancelled closed as 'cancelled'
    let gl_all = rpc
        .request("gate.list", json!({ "taskId": tid }), 5_000)
        .await
        .unwrap();
    let all = gl_all["gates"].as_array().unwrap();
    assert_eq!(
        all.len(),
        4,
        "setWidget/notify/form must create 0 Gates, expected 4 dialog Gates total: {}",
        gl_all
    );
    assert!(
        all.iter()
            .all(|g| g.get("kind").and_then(Value::as_str) != Some("ask_user")),
        "no ask_user Gate should be produced"
    );
    assert!(
        all.iter()
            .any(|g| g.get("status").and_then(Value::as_str) == Some("cancelled")),
        "omp cancel must transition open Gate row to cancelled: {}",
        gl_all
    );

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}
