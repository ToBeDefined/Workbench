use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use workstation_domain::DomainError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WireErrorPayload {
    pub code: String,
    pub domain_code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl WireErrorPayload {
    pub fn new(
        code: &str,
        message: impl Into<String>,
        reason_code: Option<String>,
        retryable: bool,
        details: Option<Value>,
    ) -> Self {
        Self {
            code: code.to_string(),
            domain_code: code.to_string(),
            message: message.into(),
            reason_code,
            retryable,
            details,
        }
    }

    pub fn from_domain(e: &DomainError) -> Self {
        Self {
            code: e.rpc_code().to_string(),
            domain_code: e.code().to_string(),
            message: e.safe_message(),
            reason_code: None,
            retryable: e.retryable(),
            details: Some(e.details_value()),
        }
    }

    pub fn to_value(&self) -> Value {
        let mut v = json!({
            "code": self.code,
            "domainCode": self.domain_code,
            "message": self.message,
            "retryable": self.retryable,
        });
        if let Some(obj) = v.as_object_mut() {
            if let Some(rc) = &self.reason_code {
                obj.insert("reasonCode".to_string(), json!(rc));
            }
            if let Some(det) = &self.details {
                obj.insert("details".to_string(), det.clone());
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_value_matches_serde_when_reason_code_is_none() {
        let payload = WireErrorPayload::new("INVALID_INPUT", "bad field", None, false, None);
        let manual = payload.to_value();
        let via_serde = serde_json::to_value(&payload).unwrap();
        assert_eq!(manual, via_serde);
        assert!(manual.get("reasonCode").is_none());
        assert!(manual.get("details").is_none());
        assert_eq!(manual["code"], json!("INVALID_INPUT"));
        assert_eq!(manual["domainCode"], json!("INVALID_INPUT"));
        assert_eq!(manual["message"], json!("bad field"));
        assert_eq!(manual["retryable"], json!(false));
    }

    #[test]
    fn to_value_matches_serde_when_reason_code_and_details_are_present() {
        let payload = WireErrorPayload::new(
            "POLICY_DENIED",
            "blocked by rule",
            Some("FORCE_LOCKED".to_string()),
            true,
            Some(json!({ "actor": "agent-1" })),
        );
        let manual = payload.to_value();
        let via_serde = serde_json::to_value(&payload).unwrap();
        assert_eq!(manual, via_serde);
        assert_eq!(manual["reasonCode"], json!("FORCE_LOCKED"));
        assert_eq!(manual["details"], json!({ "actor": "agent-1" }));
        assert_eq!(manual["retryable"], json!(true));

        let round_tripped: WireErrorPayload = serde_json::from_value(manual).unwrap();
        assert_eq!(round_tripped, payload);
    }

    #[test]
    fn from_domain_populates_codes_retryable_and_details_and_omits_reason_code() {
        let busy = DomainError::StorageBusy { backoff_ms: 250 };
        let payload = WireErrorPayload::from_domain(&busy);
        assert_eq!(payload.code, "STORAGE_BUSY");
        assert_eq!(payload.domain_code, "STORAGE_BUSY");
        assert_eq!(payload.message, busy.safe_message());
        assert_eq!(payload.reason_code, None);
        assert!(payload.retryable);
        assert_eq!(payload.details, Some(busy.details_value()));
        assert_eq!(payload.to_value(), serde_json::to_value(&payload).unwrap());
        assert!(payload.to_value().get("reasonCode").is_none());

        let snapshot_missing = DomainError::SnapshotNotFound {
            task_id: "t-1".to_string(),
            graph_version: 4,
        };
        let snap_payload = WireErrorPayload::from_domain(&snapshot_missing);
        assert_eq!(snap_payload.code, "NOT_FOUND");
        assert_eq!(snap_payload.domain_code, "SNAPSHOT_NOT_FOUND");
        assert!(!snap_payload.retryable);
        assert_eq!(
            snap_payload.to_value(),
            serde_json::to_value(&snap_payload).unwrap()
        );
    }
}
