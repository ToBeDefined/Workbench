use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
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
            "reasonCode": self.reason_code,
            "retryable": self.retryable,
        });
        if let (Some(obj), Some(det)) = (v.as_object_mut(), &self.details) {
            obj.insert("details".to_string(), det.clone());
        }
        v
    }
}
