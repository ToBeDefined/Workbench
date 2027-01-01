use serde_json::Value;
use workstation_application::AppError;
use workstation_domain::DomainError;

pub fn new_id(prefix: &str) -> String {
    format!("{}_{}", prefix, uuid::Uuid::new_v4().simple())
}

pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

pub fn canonical_json(v: &Value) -> String {
    fn canon(v: &Value) -> String {
        match v {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                let inner: Vec<String> = keys
                    .into_iter()
                    .map(|k| {
                        format!(
                            "{}:{}",
                            serde_json::to_string(k).unwrap_or_default(),
                            canon(&map[k])
                        )
                    })
                    .collect();
                format!("{{{}}}", inner.join(","))
            }
            Value::Array(arr) => {
                let items: Vec<String> = arr.iter().map(canon).collect();
                format!("[{}]", items.join(","))
            }
            other => serde_json::to_string(other).unwrap_or_default(),
        }
    }
    canon(v)
}

pub fn action_digest(action: &Value) -> String {
    format!("sha256:{}", sha256_hex(canonical_json(action).as_bytes()))
}

pub fn map_repo_anyhow(ae: anyhow::Error) -> AppError {
    if let Some(app) = ae.downcast_ref::<AppError>() {
        return app.clone();
    }
    if let Some(dom) = ae.downcast_ref::<DomainError>() {
        return AppError::Domain(dom.clone());
    }
    if let Some(re) = ae.downcast_ref::<rusqlite::Error>() {
        if let rusqlite::Error::SqliteFailure(code, _) = re
            && (code.code == rusqlite::ErrorCode::DatabaseBusy
                || code.code == rusqlite::ErrorCode::DatabaseLocked)
        {
            return AppError::Domain(DomainError::StorageBusy { backoff_ms: 200 });
        }
        return AppError::infra("INTERNAL_ERROR", re.to_string(), false);
    }
    let s = ae.to_string();
    if let Some((code, msg)) = s.split_once(':') {
        match code {
            "INVALID_INPUT" => return AppError::infra("INVALID_INPUT", msg, false),
            "NOT_FOUND" => return AppError::infra("NOT_FOUND", msg, false),
            "GATE_NOT_FOUND" => return AppError::infra("GATE_NOT_FOUND", msg, false),
            "GATE_ALREADY_RESOLVED" => return AppError::infra("GATE_ALREADY_RESOLVED", msg, false),
            "VERSION_CONFLICT" => return AppError::infra("VERSION_CONFLICT", msg, false),
            "WORKSPACE_BUSY" => return AppError::infra("WORKSPACE_BUSY", msg, false),
            "POOL_EXHAUSTED" => return AppError::infra("POOL_EXHAUSTED", msg, false),
            "POLICY_DENIED" => return AppError::infra("POLICY_DENIED", msg, false),
            "SLOT_NOT_LEASED" => return AppError::infra("SLOT_NOT_LEASED", msg, false),
            _ => {}
        }
    }
    AppError::infra("INTERNAL_ERROR", s, false)
}
