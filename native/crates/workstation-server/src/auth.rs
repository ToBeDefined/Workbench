use crate::store::Store;
use crate::types::*;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

const B64_URL: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

pub type InviteEntry = (Vec<String>, i64, String);
type VerifiedToken = (Vec<String>, String, Option<String>);

pub struct AuthManager {
    pub store: Store,
    pub signing_key: SigningKey,
    fail_locks: Mutex<HashMap<String, (u32, i64)>>,
    pub invites: Mutex<HashMap<String, InviteEntry>>,
}

impl AuthManager {
    pub fn load_or_init(store: Store, home: &Path) -> Arc<Self> {
        std::fs::create_dir_all(home).ok();
        let key_path = home.join("server-ed25519.key");
        let sk = if key_path.exists() {
            let bytes = std::fs::read(&key_path).unwrap_or_default();
            if bytes.len() == 32 {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&bytes);
                SigningKey::from_bytes(&arr)
            } else {
                Self::fresh_key(&key_path)
            }
        } else {
            Self::fresh_key(&key_path)
        };
        Arc::new(Self {
            store,
            signing_key: sk,
            fail_locks: Mutex::new(HashMap::new()),
            invites: Mutex::new(HashMap::new()),
        })
    }

    fn fresh_key(path: &Path) -> SigningKey {
        let mut secret = [0u8; 32];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut secret);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(path)
                .and_then(|mut f| std::io::Write::write_all(&mut f, &secret));
        }
        #[cfg(not(unix))]
        {
            let _ = std::fs::write(path, secret);
        }
        SigningKey::from_bytes(&secret)
    }

    pub fn is_ip_locked(&self, ip: &str) -> bool {
        let map = self.fail_locks.lock();
        map.get(ip)
            .map(|(_, until)| *until > now_ms())
            .unwrap_or(false)
    }

    pub fn record_auth_failure(&self, ip: &str) {
        let mut map = self.fail_locks.lock();
        let now = now_ms();
        let entry = map.entry(ip.to_string()).or_insert((0, 0));
        if entry.1 > 0 && entry.1 < now {
            entry.0 = 0;
        }
        entry.0 += 1;
        if entry.0 >= 8 {
            entry.1 = now + 60_000;
            entry.0 = 0;
        }
    }

    pub fn record_auth_success(&self, ip: &str) {
        self.fail_locks.lock().remove(ip);
    }

    pub async fn create_token(
        &self,
        principal_id: &str,
        scopes: Vec<String>,
        ttl_ms: Option<i64>,
        jwk: Option<Value>,
        kind: &str,
    ) -> RpcResult<Value> {
        let mut secret = [0u8; 32];
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut secret);
        let token = format!("workstation_{}", B64_URL.encode(secret));
        let token_hash = sha256_hex(token.as_bytes());
        let exp = ttl_ms.map(|t| now_ms() + t);
        let jkt = jwk.as_ref().map(jwk_thumbprint);
        let scopes_c = scopes.clone();
        let pid = principal_id.to_string();
        let kd = kind.to_string();
        let token_c = token.clone();
        self.store.db.run(move |conn| -> anyhow::Result<()> {
            conn.execute("INSERT INTO auth_tokens(token_hash,principal_id,scopes_json,kind,created_at,expires_at,revoked,jwk_thumbprint) VALUES (?,?,?,?,?,?,0,?)",
                rusqlite::params![token_hash, pid, serde_json::to_string(&scopes_c)?, kd, now_ms(), exp, jkt])?;
            Ok(())
        }).await.map_err(internal_err)?;
        Ok(
            json!({ "token": token_c, "tokenType": if jwk.is_some() { "DPoP" } else { "Bearer" }, "principalId": principal_id, "scopes": scopes, "expiresAt": exp }),
        )
    }

    pub async fn verify_token(&self, token: &str) -> Option<VerifiedToken> {
        let h = sha256_hex(token.as_bytes());
        self.store.db.run(move |conn| -> anyhow::Result<Option<VerifiedToken>> {
            let res = conn.query_row("SELECT scopes_json, principal_id, expires_at, revoked, jwk_thumbprint FROM auth_tokens WHERE token_hash=?1", rusqlite::params![h], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, i64>(3)?, r.get::<_, Option<String>>(4)?))
            }).ok();
            if let Some((sj, pid, exp, rev, thumb)) = res {
                if rev != 0 { return Ok(None); }
                if let Some(e) = exp { if e < now_ms() { return Ok(None); } }
                let scopes: Vec<String> = serde_json::from_str(&sj).unwrap_or_default();
                return Ok(Some((scopes, pid, thumb)));
            }
            Ok(None)
        }).await.ok().flatten()
    }

    pub fn sign_server_token(&self, payload: Value) -> String {
        let b64p = B64_URL.encode(serde_json::to_vec(&payload).unwrap_or_default());
        let sig = self.signing_key.sign(b64p.as_bytes());
        format!("{}.{}", b64p, B64_URL.encode(sig.to_bytes()))
    }

    pub async fn dpop_verify(
        &self,
        proof_jwt: &str,
        expected_method: &str,
        expected_htu: &str,
    ) -> Result<Value, String> {
        let parts: Vec<&str> = proof_jwt.split('.').collect();
        if parts.len() != 3 {
            return Err("dpop proof must have 3 segments".into());
        }
        let header_bytes = B64_URL
            .decode(parts[0])
            .map_err(|_| "bad header b64".to_string())?;
        let payload_bytes = B64_URL
            .decode(parts[1])
            .map_err(|_| "bad payload b64".to_string())?;
        let sig_bytes = B64_URL
            .decode(parts[2])
            .map_err(|_| "bad sig b64".to_string())?;
        let header: Value =
            serde_json::from_slice(&header_bytes).map_err(|_| "bad header json".to_string())?;
        if header.get("alg").and_then(Value::as_str) != Some("EdDSA")
            || header.get("typ").and_then(Value::as_str) != Some("dpop+jwt")
        {
            return Err("alg/typ must be EdDSA / dpop+jwt".into());
        }
        let jwk = header.get("jwk").cloned().ok_or("missing jwk")?;
        if jwk.get("kty").and_then(Value::as_str) != Some("OKP")
            || jwk.get("crv").and_then(Value::as_str) != Some("Ed25519")
        {
            return Err("jwk must be OKP Ed25519".into());
        }
        let x_b64 = jwk
            .get("x")
            .and_then(Value::as_str)
            .ok_or("missing jwk.x")?;
        let x_bytes = B64_URL.decode(x_b64).map_err(|_| "bad x b64".to_string())?;
        if x_bytes.len() != 32 {
            return Err("jwk.x must be 32 bytes".into());
        }
        let mut pk = [0u8; 32];
        pk.copy_from_slice(&x_bytes);
        let vk = VerifyingKey::from_bytes(&pk).map_err(|_| "invalid pubkey".to_string())?;
        if sig_bytes.len() != 64 {
            return Err("bad signature length".into());
        }
        let mut sb = [0u8; 64];
        sb.copy_from_slice(&sig_bytes);
        let sig = Signature::from_bytes(&sb);
        let signing_input = format!("{}.{}", parts[0], parts[1]);
        vk.verify_strict(signing_input.as_bytes(), &sig)
            .map_err(|_| "signature verification failed".to_string())?;

        let payload: Value =
            serde_json::from_slice(&payload_bytes).map_err(|_| "bad payload json".to_string())?;
        let htm = payload.get("htm").and_then(Value::as_str).unwrap_or("");
        if !htm.eq_ignore_ascii_case(expected_method) {
            return Err(format!("htm mismatch: {} != {}", htm, expected_method));
        }
        let htu = payload.get("htu").and_then(Value::as_str).unwrap_or("");
        if normalize_htu(htu) != normalize_htu(expected_htu) {
            return Err(format!("htu mismatch: {} != {}", htu, expected_htu));
        }
        let iat = payload.get("iat").and_then(Value::as_i64).unwrap_or(0);
        let now_s = now_ms() / 1000;
        if (now_s - iat).abs() > 120 {
            return Err("iat outside allowed clock window".into());
        }
        let jti = payload.get("jti").and_then(Value::as_str).unwrap_or("");
        if jti.len() < 8 || jti.len() > 128 {
            return Err("invalid jti".into());
        }

        let jti_c = jti.to_string();
        let inserted = self
            .store
            .db
            .run(move |conn| -> anyhow::Result<bool> {
                let n = conn.execute(
                    "INSERT OR IGNORE INTO dpop_jti(jti, seen_at) VALUES (?, ?)",
                    rusqlite::params![jti_c, now_ms()],
                )?;
                Ok(n == 1)
            })
            .await
            .unwrap_or(false);
        if !inserted {
            return Err("dpop replay detected (jti already seen)".into());
        }
        Ok(jwk)
    }

    pub fn jwk_thumbprint_of(jwk: &Value) -> String {
        jwk_thumbprint(jwk)
    }

    pub fn verify_totp(&self, secret_hex: &str, code: &str) -> bool {
        use hmac::{Hmac, Mac};
        type HmacSha1 = Hmac<sha1::Sha1>;
        let code = code.trim();
        if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
        let Ok(secret) = hex::decode(secret_hex) else {
            return false;
        };
        let now_counter = (now_ms() / 1000 / 30) as u64;
        for offset in [-1i64, 0, 1] {
            let ctr = (now_counter as i64 + offset) as u64;
            let Ok(mut mac) = HmacSha1::new_from_slice(&secret) else {
                continue;
            };
            mac.update(&ctr.to_be_bytes());
            let digest = mac.finalize().into_bytes();
            let o = (digest[19] & 0x0f) as usize;
            let bin = ((u32::from(digest[o]) & 0x7f) << 24)
                | (u32::from(digest[o + 1]) << 16)
                | (u32::from(digest[o + 2]) << 8)
                | u32::from(digest[o + 3]);
            let otp = bin % 1_000_000;
            if format!("{:06}", otp) == code {
                return true;
            }
        }
        false
    }
}

pub fn jwk_thumbprint(jwk: &Value) -> String {
    let canon = json!({
        "crv": jwk.get("crv").and_then(Value::as_str).unwrap_or("Ed25519"),
        "kty": "OKP",
        "x": jwk.get("x").and_then(Value::as_str).unwrap_or("")
    });
    B64_URL.encode(sha256_hex(crate::types::canonical_json(&canon).as_bytes()).as_bytes())
}

fn normalize_htu(u: &str) -> String {
    let s = u.replace("wss://", "https://").replace("ws://", "http://");
    if let Some(pos) = s.find("://") {
        let rest = &s[pos + 3..];
        if let Some(slash) = rest.find('/') {
            return format!("http://localhost{}", &rest[slash..]);
        }
        return "http://localhost/".into();
    }
    s
}
