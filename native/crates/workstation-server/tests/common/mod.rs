#![allow(dead_code)]

use base64::Engine as _;
use ed25519_dalek::{Signer, SigningKey};
use futures::{Stream, StreamExt};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use std::time::Duration;
use tokio_tungstenite::tungstenite::{Error as WsError, Message as WsMsg};
use workstation_server::types::now_ms;

pub fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub fn make_jwk(sk: &SigningKey) -> Value {
    json!({
        "kty": "OKP",
        "crv": "Ed25519",
        "x": b64url(&sk.verifying_key().to_bytes()),
    })
}

pub fn make_dpop_jwt_with_iat(
    sk: &SigningKey,
    jwk: &Value,
    method: &str,
    htu: &str,
    jti: &str,
    iat: i64,
) -> String {
    let hdr =
        serde_json::to_vec(&json!({ "alg": "EdDSA", "typ": "dpop+jwt", "jwk": jwk })).unwrap();
    let pay = serde_json::to_vec(&json!({
        "jti": jti,
        "htm": method,
        "htu": htu,
        "iat": iat,
    }))
    .unwrap();
    let signing = format!("{}.{}", b64url(&hdr), b64url(&pay));
    let sig = sk.sign(signing.as_bytes());
    format!("{}.{}", signing, b64url(&sig.to_bytes()))
}

pub fn make_dpop_jwt(sk: &SigningKey, jwk: &Value, method: &str, htu: &str, jti: &str) -> String {
    make_dpop_jwt_with_iat(sk, jwk, method, htu, jti, now_ms() / 1000)
}

pub fn make_dpop(sk: &SigningKey, method: &str, htu: &str, jti: &str) -> String {
    let jwk = make_jwk(sk);
    make_dpop_jwt(sk, &jwk, method, htu, jti)
}

pub fn compute_totp_hex(secret_hex: &str, counter: u64) -> String {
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

pub async fn recv_ws_rpc<S>(ws: &mut S) -> Value
where
    S: Stream<Item = Result<WsMsg, WsError>> + Unpin,
{
    for _ in 0..50 {
        let res = tokio::time::timeout(Duration::from_secs(3), ws.next()).await;
        if let Ok(Some(Ok(WsMsg::Text(t)))) = res {
            if let Ok(v) = serde_json::from_str::<Value>(&t)
                && v.get("id").is_some()
            {
                return v;
            }
        } else {
            break;
        }
    }
    Value::Null
}

pub async fn recv_ws_id<S>(ws: &mut S, want_id: &str) -> Value
where
    S: Stream<Item = Result<WsMsg, WsError>> + Unpin,
{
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

pub async fn recv_ws_json_strict<S>(ws: &mut S) -> Value
where
    S: Stream<Item = Result<WsMsg, WsError>> + Unpin,
{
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

pub async fn recv_text<S>(ws: &mut S) -> String
where
    S: Stream<Item = Result<WsMsg, WsError>> + Unpin,
{
    for _ in 0..20 {
        let res = tokio::time::timeout(Duration::from_secs(3), ws.next()).await;
        if let Ok(Some(Ok(m))) = res {
            if let WsMsg::Text(t) = m {
                return t.to_string();
            }
        } else {
            return String::new();
        }
    }
    String::new()
}

pub async fn recv_text_untimed<S>(ws: &mut S) -> String
where
    S: Stream<Item = Result<WsMsg, WsError>> + Unpin,
{
    while let Some(Ok(m)) = ws.next().await {
        if let WsMsg::Text(t) = m {
            return t.to_string();
        }
    }
    panic!("websocket closed before text response");
}

pub async fn drain_ws<S>(ws: &mut S, timeout: Duration) -> Vec<Value>
where
    S: Stream<Item = Result<WsMsg, WsError>> + Unpin,
{
    let mut out = Vec::new();
    loop {
        let res = tokio::time::timeout(timeout, ws.next()).await;
        match res {
            Ok(Some(Ok(WsMsg::Text(t)))) => {
                if let Ok(v) = serde_json::from_str::<Value>(&t) {
                    out.push(v);
                }
            }
            _ => break,
        }
    }
    out
}
