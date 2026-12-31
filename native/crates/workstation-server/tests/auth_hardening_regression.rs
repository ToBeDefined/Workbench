use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use workstation_server::ServerConfig;
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::start_server;
use workstation_server::types::now_ms;

fn make_jwk(sk: &SigningKey) -> Value {
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    json!({
        "kty": "OKP",
        "crv": "Ed25519",
        "x": b64.encode(sk.verifying_key().to_bytes())
    })
}

fn make_dpop(sk: &SigningKey, htm: &str, htu: &str, jti: &str) -> String {
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let hdr = json!({
        "alg": "EdDSA",
        "typ": "dpop+jwt",
        "jwk": make_jwk(sk),
    });
    let pay = json!({
        "htm": htm,
        "htu": htu,
        "iat": now_ms() / 1000,
        "jti": jti,
    });
    let s1 = b64.encode(serde_json::to_vec(&hdr).unwrap());
    let s2 = b64.encode(serde_json::to_vec(&pay).unwrap());
    let sig = sk.sign(format!("{s1}.{s2}").as_bytes());
    format!("{s1}.{s2}.{}", b64.encode(sig.to_bytes()))
}

fn compute_totp_hex(secret_hex: &str, counter: u64) -> String {
    use hmac::{Hmac, Mac};
    type HmacSha1 = Hmac<sha1::Sha1>;
    let secret = hex::decode(secret_hex).unwrap();
    let mut mac = HmacSha1::new_from_slice(&secret).unwrap();
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let o = (digest[19] & 0x0f) as usize;
    let bin = ((u32::from(digest[o]) & 0x7f) << 24)
        | (u32::from(digest[o + 1]) << 16)
        | (u32::from(digest[o + 2]) << 8)
        | u32::from(digest[o + 3]);
    format!("{:06}", bin % 1_000_000)
}

async fn recv_ws(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Value {
    let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("ws recv timeout")
        .expect("ws stream open")
        .expect("ws frame ok");
    match msg {
        WsMsg::Text(t) => serde_json::from_str(&t).unwrap(),
        other => panic!("unexpected ws message: {:?}", other),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_dpop_rejects_foreign_htu_and_unbound_tokens() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = std::env::temp_dir().join(format!("ws-auth-dpop-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);

    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        wss_bind: Some("127.0.0.1:0".into()),
        wss_plain_loopback: true,
        ..Default::default()
    })
    .await
    .unwrap();
    let addr = handle.local_addr.lock().unwrap().unwrap();
    let ws_url = format!("ws://{}/workstation", addr);
    let actual_htu = format!("http://{}/workstation", addr);
    let local = RpcPipe::connect(&sock).await.unwrap();

    let sk = SigningKey::from_bytes(&[31u8; 32]);
    let jwk = make_jwk(&sk);

    let bound_token = local
        .request(
            "auth.createToken",
            json!({
                "principalId": "audit-dpop-user",
                "scopes": ["task:read"],
                "ttlMs": 600_000,
                "jwk": jwk,
            }),
            5_000,
        )
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let unbound_token = local
        .request(
            "auth.createToken",
            json!({
                "principalId": "audit-unbound-user",
                "scopes": ["task:read"],
                "ttlMs": 600_000,
            }),
            5_000,
        )
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let wrong_port = if addr.port() == u16::MAX {
        addr.port() - 1
    } else {
        addr.port() + 1
    };

    let negative_cases = [
        // Case 1: client-supplied foreign htu echoed in params.htu
        (
            "case-1-foreign-echo",
            bound_token.as_str(),
            "https://unrelated.invalid:4444/wb-audit-marker".to_string(),
            "https://unrelated.invalid:4444/wb-audit-marker".to_string(),
        ),
        // Case 2: foreign host/port in DPoP JWT with actual server URI in params.htu
        (
            "case-2-foreign-host",
            bound_token.as_str(),
            "https://unrelated.invalid:4444/workstation".to_string(),
            actual_htu.clone(),
        ),
        // Case 3: foreign port
        (
            "case-3-foreign-port",
            bound_token.as_str(),
            format!("http://127.0.0.1:{wrong_port}/workstation"),
            actual_htu.clone(),
        ),
        // Case 4: foreign path
        (
            "case-4-foreign-path",
            bound_token.as_str(),
            format!("http://{}/other", addr),
            actual_htu.clone(),
        ),
        // Case 5: relative path without scheme/host
        (
            "case-5-relative-path",
            bound_token.as_str(),
            "/workstation".to_string(),
            "/workstation".to_string(),
        ),
        // Case 6: unbound token with ephemeral key and matching server URI
        (
            "case-6-unbound-token",
            unbound_token.as_str(),
            actual_htu.clone(),
            actual_htu.clone(),
        ),
    ];

    // Keep failures below the 8-attempt IP lockout threshold (6 negative cases)
    for (idx, (label, tok, proof_htu, param_htu)) in negative_cases.iter().enumerate() {
        let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        let proof = make_dpop(&sk, "WS", proof_htu, &format!("jti_neg_case_{idx:02}"));
        ws.send(WsMsg::Text(
            json!({
                "id": label,
                "method": "auth.login",
                "params": { "token": tok, "dpop": proof, "htu": param_htu }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let resp = recv_ws(&mut ws).await;
        assert_eq!(
            resp["error"]["code"], "UNAUTHENTICATED",
            "{label} must be rejected with UNAUTHENTICATED, got: {resp}"
        );
    }

    // Positive check: server ignores bogus params.htu when DPoP proof matches server-derived URI
    {
        let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        let proof = make_dpop(&sk, "WS", &actual_htu, "jti_pos_exact_uri");
        ws.send(WsMsg::Text(
            json!({
                "id": "pos-1",
                "method": "auth.login",
                "params": {
                    "token": bound_token,
                    "dpop": proof,
                    "htu": "https://attacker.invalid/ignored"
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let resp = recv_ws(&mut ws).await;
        assert_eq!(
            resp["result"]["ok"], true,
            "valid bound token + server-matching DPoP proof must succeed: {resp}"
        );
    }

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_dpop_public_base_url_enforced_for_reverse_proxy() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = std::env::temp_dir().join(format!("ws-auth-proxy-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);

    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        wss_bind: Some("127.0.0.1:0".into()),
        wss_plain_loopback: true,
        public_base_url: Some("https://workstation.example.com".into()),
        ..Default::default()
    })
    .await
    .unwrap();
    let addr = handle.local_addr.lock().unwrap().unwrap();
    let ws_url = format!("ws://{}/workstation", addr);
    let local = RpcPipe::connect(&sock).await.unwrap();

    let sk = SigningKey::from_bytes(&[33u8; 32]);
    let token = local
        .request(
            "auth.createToken",
            json!({
                "principalId": "proxy-user",
                "scopes": ["task:read"],
                "ttlMs": 600_000,
                "jwk": make_jwk(&sk),
            }),
            5_000,
        )
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    // Proof signed for internal loopback URL is rejected when public_base_url is configured
    {
        let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        let internal_htu = format!("http://{}/workstation", addr);
        let proof = make_dpop(&sk, "WS", &internal_htu, "jti_proxy_internal");
        ws.send(WsMsg::Text(
            json!({
                "id": "p-bad",
                "method": "auth.login",
                "params": { "token": token, "dpop": proof }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let resp = recv_ws(&mut ws).await;
        assert_eq!(
            resp["error"]["code"], "UNAUTHENTICATED",
            "internal loopback htu must be rejected when public_base_url is set: {resp}"
        );
    }

    // Proof signed for configured public base URL + request path succeeds
    {
        let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        let proof = make_dpop(
            &sk,
            "WS",
            "https://workstation.example.com/workstation",
            "jti_proxy_public",
        );
        ws.send(WsMsg::Text(
            json!({
                "id": "p-ok",
                "method": "auth.login",
                "params": { "token": token, "dpop": proof }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let resp = recv_ws(&mut ws).await;
        assert_eq!(
            resp["result"]["ok"], true,
            "public_base_url htu must succeed: {resp}"
        );
    }

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_step_up_requires_gate_resolve_scope_and_rejects_totp_replay() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = std::env::temp_dir().join(format!("ws-auth-stepup-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let totp_hex = "3132333435363738393031323334353637383930";

    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        wss_bind: Some("127.0.0.1:0".into()),
        wss_plain_loopback: true,
        totp_secret_hex: Some(totp_hex.into()),
        ..Default::default()
    })
    .await
    .unwrap();
    let addr = handle.local_addr.lock().unwrap().unwrap();
    let ws_url = format!("ws://{}/workstation", addr);
    let expected_htu = format!("http://{}/workstation", addr);
    let local = RpcPipe::connect(&sock).await.unwrap();

    let sk = SigningKey::from_bytes(&[37u8; 32]);
    let jwk = make_jwk(&sk);

    let read_only_token = local
        .request(
            "auth.createToken",
            json!({
                "principalId": "readonly-user",
                "scopes": ["task:read"],
                "ttlMs": 600_000,
                "jwk": jwk,
            }),
            5_000,
        )
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let gate_token = local
        .request(
            "auth.createToken",
            json!({
                "principalId": "gate-operator",
                "scopes": ["task:read", "gate:resolve"],
                "ttlMs": 600_000,
                "jwk": jwk,
            }),
            5_000,
        )
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let valid_code = compute_totp_hex(totp_hex, (now_ms() / 1000 / 30) as u64);

    // 1. task:read-only remote caller is rejected with scope_missing before TOTP is consumed
    {
        let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        let proof = make_dpop(&sk, "WS", &expected_htu, "jti_stepup_ro_1");
        ws.send(WsMsg::Text(
            json!({
                "id": "login-ro",
                "method": "auth.login",
                "params": { "token": read_only_token, "dpop": proof }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        assert_eq!(recv_ws(&mut ws).await["result"]["ok"], true);

        ws.send(WsMsg::Text(
            json!({
                "id": "su-ro",
                "method": "auth.stepUp",
                "params": { "totpCode": valid_code, "jwk": jwk }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let resp = recv_ws(&mut ws).await;
        assert_eq!(
            resp["error"]["code"], "POLICY_DENIED",
            "task:read-only auth.stepUp must be rejected: {resp}"
        );
        assert_eq!(
            resp["error"]["reasonCode"], "scope_missing",
            "expected scope_missing reasonCode: {resp}"
        );
    }

    // 2. gate:resolve caller succeeds on first use, then replay of the same TOTP code is rejected
    {
        let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        let proof = make_dpop(&sk, "WS", &expected_htu, "jti_stepup_gate_1");
        ws.send(WsMsg::Text(
            json!({
                "id": "login-gate",
                "method": "auth.login",
                "params": { "token": gate_token, "dpop": proof }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        assert_eq!(recv_ws(&mut ws).await["result"]["ok"], true);

        ws.send(WsMsg::Text(
            json!({
                "id": "stepup-1",
                "method": "auth.stepUp",
                "params": { "totpCode": valid_code, "jwk": jwk }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let step1 = recv_ws(&mut ws).await;
        let scopes = step1["result"]["scopes"]
            .as_array()
            .expect("step1 must return scopes array");
        assert!(
            scopes
                .iter()
                .any(|s| s.as_str() == Some("gate:resolve:elevated")),
            "step1 must mint gate:resolve:elevated: {step1}"
        );

        ws.send(WsMsg::Text(
            json!({
                "id": "stepup-2",
                "method": "auth.stepUp",
                "params": { "totpCode": valid_code, "jwk": jwk }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let step2 = recv_ws(&mut ws).await;
        assert_eq!(
            step2["error"]["code"], "POLICY_DENIED",
            "replayed TOTP code must be rejected: {step2}"
        );
    }

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_step_up_locks_out_after_repeated_invalid_totp_attempts() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = std::env::temp_dir().join(format!("ws-auth-lockout-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let totp_hex = "3132333435363738393031323334353637383930";

    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        wss_bind: Some("127.0.0.1:0".into()),
        wss_plain_loopback: true,
        totp_secret_hex: Some(totp_hex.into()),
        ..Default::default()
    })
    .await
    .unwrap();
    let addr = handle.local_addr.lock().unwrap().unwrap();
    let ws_url = format!("ws://{}/workstation", addr);
    let expected_htu = format!("http://{}/workstation", addr);
    let local = RpcPipe::connect(&sock).await.unwrap();

    let sk = SigningKey::from_bytes(&[41u8; 32]);
    let jwk = make_jwk(&sk);
    let gate_token = local
        .request(
            "auth.createToken",
            json!({
                "principalId": "brute-force-tester",
                "scopes": ["gate:resolve"],
                "ttlMs": 600_000,
                "jwk": jwk,
            }),
            5_000,
        )
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let proof = make_dpop(&sk, "WS", &expected_htu, "jti_stepup_lockout_1");
    ws.send(WsMsg::Text(
        json!({
            "id": "login",
            "method": "auth.login",
            "params": { "token": gate_token, "dpop": proof }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    assert_eq!(recv_ws(&mut ws).await["result"]["ok"], true);

    let mut saw_rate_limited = false;
    for i in 0..12 {
        ws.send(WsMsg::Text(
            json!({
                "id": format!("bad-{i}"),
                "method": "auth.stepUp",
                "params": { "totpCode": "000000", "jwk": jwk }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let resp = recv_ws(&mut ws).await;
        if resp["error"]["code"] == "RATE_LIMITED" {
            assert_eq!(
                resp["error"]["reasonCode"], "locked",
                "RATE_LIMITED must set reasonCode=locked: {resp}"
            );
            saw_rate_limited = true;
            break;
        }
    }
    assert!(
        saw_rate_limited,
        "repeated invalid auth.stepUp attempts must trigger RATE_LIMITED lockout"
    );

    handle.shutdown().await;
    let _ = std::fs::remove_file(&sock);
}
