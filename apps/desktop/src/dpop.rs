use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signer, SigningKey};
use rand_core::{OsRng, RngCore};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct DPoPKey {
    signing: SigningKey,
}

impl DPoPKey {
    pub fn load_or_create(dir: &Path) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        let path = dir.join("desktop-dpop.key");
        if let Ok(raw) = fs::read(&path)
            && (raw.len() == 32 || raw.len() == 64)
            && let Ok(seed) = <[u8; 32]>::try_from(&raw[..32])
        {
            return Ok(Self {
                signing: SigningKey::from_bytes(&seed),
            });
        }
        let key = Self::generate_ephemeral();
        write_private_seed(&path, &key.seed())?;
        Ok(key)
    }

    pub fn generate_ephemeral() -> Self {
        let mut seed = [0u8; 32];
        OsRng.fill_bytes(&mut seed);
        Self {
            signing: SigningKey::from_bytes(&seed),
        }
    }

    #[cfg(test)]
    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self {
            signing: SigningKey::from_bytes(&seed),
        }
    }

    pub fn seed(&self) -> [u8; 32] {
        self.signing.to_bytes()
    }

    pub fn public_jwk_value(&self) -> Value {
        json!({
            "kty": "OKP",
            "crv": "Ed25519",
            "x": URL_SAFE_NO_PAD.encode(self.signing.verifying_key().to_bytes()),
        })
    }

    pub fn public_jwk_json(&self) -> String {
        let x = URL_SAFE_NO_PAD.encode(self.signing.verifying_key().to_bytes());
        format!(r#"{{"crv":"Ed25519","kty":"OKP","x":"{x}"}}"#)
    }

    pub fn thumbprint(&self) -> String {
        let sum = Sha256::digest(self.public_jwk_json().as_bytes());
        URL_SAFE_NO_PAD.encode(sum)
    }

    pub fn proof(&self, htm: &str, htu: &str) -> String {
        let mut jti_bytes = [0u8; 16];
        OsRng.fill_bytes(&mut jti_bytes);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let header = json!({
            "alg": "EdDSA",
            "typ": "dpop+jwt",
            "jwk": self.public_jwk_value(),
        });
        let payload = json!({
            "jti": hex::encode(jti_bytes),
            "htm": htm,
            "htu": htu,
            "iat": now,
        });
        let hb = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).unwrap_or_default());
        let pb = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).unwrap_or_default());
        let signing_input = format!("{hb}.{pb}");
        let sig = self.signing.sign(signing_input.as_bytes());
        format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(sig.to_bytes()))
    }
}

fn write_private_seed(path: &Path, seed: &[u8; 32]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true).mode(0o600);
        let mut f = opts.open(path)?;
        f.write_all(seed)?;
        f.sync_all()?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, seed)
    }
}

pub fn default_dpop_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".workstation")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};

    #[test]
    fn jwk_thumbprint_and_proof_signature_roundtrip() {
        let key = DPoPKey::from_seed([7u8; 32]);
        let canonical = key.public_jwk_json();
        assert!(canonical.starts_with(r#"{"crv":"Ed25519","kty":"OKP","x":"#));
        assert_eq!(key.thumbprint().len(), 43);

        let proof = key.proof("WS", "/workstation");
        let parts: Vec<&str> = proof.split('.').collect();
        assert_eq!(parts.len(), 3);
        let hdr: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(hdr["alg"], "EdDSA");
        assert_eq!(hdr["typ"], "dpop+jwt");
        let pay: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(pay["htm"], "WS");
        assert_eq!(pay["htu"], "/workstation");

        let pub_bytes: [u8; 32] = key.signing.verifying_key().to_bytes();
        let vk = VerifyingKey::from_bytes(&pub_bytes).unwrap();
        let sig_bytes = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        let sig = Signature::from_slice(&sig_bytes).unwrap();
        let msg = format!("{}.{}", parts[0], parts[1]);
        vk.verify(msg.as_bytes(), &sig)
            .expect("valid ed25519 signature");
    }

    #[test]
    fn persists_32_byte_seed_with_0600_permissions() {
        let dir =
            std::env::temp_dir().join(format!("workstation-nsh-dpop-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let k1 = DPoPKey::load_or_create(&dir).unwrap();
        let k2 = DPoPKey::load_or_create(&dir).unwrap();
        assert_eq!(k1.thumbprint(), k2.thumbprint());
        let meta = fs::metadata(dir.join("desktop-dpop.key")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ephemeral_keys_are_unique_and_unwritable_path_errors() {
        let k1 = DPoPKey::generate_ephemeral();
        let k2 = DPoPKey::generate_ephemeral();
        let legacy_hardcoded = DPoPKey::from_seed([9u8; 32]);

        assert_ne!(k1.thumbprint(), k2.thumbprint());
        assert_ne!(k1.thumbprint(), legacy_hardcoded.thumbprint());
        assert_ne!(k2.thumbprint(), legacy_hardcoded.thumbprint());

        let blocker = std::env::temp_dir().join(format!(
            "workstation-nsh-dpop-unwritable-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&blocker);
        fs::write(&blocker, b"not a directory").unwrap();
        let unwritable_dir = blocker.join("nested");
        let res = DPoPKey::load_or_create(&unwritable_dir);
        let _ = fs::remove_file(&blocker);
        assert!(
            res.is_err(),
            "load_or_create should return Err for an unwritable path"
        );
    }
}
