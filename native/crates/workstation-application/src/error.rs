use workstation_domain::DomainError;

#[derive(Debug, Clone, PartialEq)]
pub enum AppError {
    Domain(DomainError),
    Infra {
        code: String,
        message: String,
        retryable: bool,
    },
    Wire {
        code: String,
        domain_code: Option<String>,
        message: String,
        retryable: bool,
        http_status: u16,
        details: Option<serde_json::Value>,
    },
}

impl AppError {
    pub fn infra(code: &str, message: impl Into<String>, retryable: bool) -> Self {
        Self::Infra {
            code: code.to_string(),
            message: message.into(),
            retryable,
        }
    }

    pub fn storage_busy() -> Self {
        Self::Domain(DomainError::StorageBusy { backoff_ms: 200 })
    }

    pub fn rpc_code(&self) -> &str {
        match self {
            Self::Domain(d) => d.rpc_code(),
            Self::Infra { code, .. } | Self::Wire { code, .. } => code.as_str(),
        }
    }

    pub fn retryable(&self) -> bool {
        match self {
            Self::Domain(d) => d.retryable(),
            Self::Infra { retryable, .. } | Self::Wire { retryable, .. } => *retryable,
        }
    }

    pub fn safe_message(&self) -> String {
        match self {
            Self::Domain(d) => d.safe_message(),
            Self::Infra { message, .. } | Self::Wire { message, .. } => message.clone(),
        }
    }

    pub fn details_value(&self) -> Option<serde_json::Value> {
        match self {
            Self::Domain(d) => Some(d.details_value()),
            Self::Infra { .. } => None,
            Self::Wire { details, .. } => details.clone(),
        }
    }
}

impl From<DomainError> for AppError {
    fn from(d: DomainError) -> Self {
        Self::Domain(d)
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.rpc_code(), self.safe_message())
    }
}

impl std::error::Error for AppError {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn domain_variant_delegates_rpc_code_retryable_message_details_and_display() {
        let conflict = DomainError::VersionConflict {
            expected: 2,
            actual: 5,
        };
        let err: AppError = conflict.clone().into();
        assert_eq!(err, AppError::Domain(conflict.clone()));
        assert_eq!(err.rpc_code(), "VERSION_CONFLICT");
        assert!(!err.retryable());
        assert_eq!(err.safe_message(), conflict.safe_message());
        assert_eq!(err.details_value(), Some(conflict.details_value()));
        assert_eq!(
            err.to_string(),
            format!("VERSION_CONFLICT: {}", conflict.safe_message())
        );

        let busy = AppError::storage_busy();
        assert_eq!(
            busy,
            AppError::Domain(DomainError::StorageBusy { backoff_ms: 200 })
        );
        assert_eq!(busy.rpc_code(), "STORAGE_BUSY");
        assert!(busy.retryable());
        assert_eq!(busy.details_value().unwrap()["backoff_ms"], json!(200));
    }

    #[test]
    fn infra_variant_exposes_fields_and_has_no_details() {
        let err = AppError::infra("IO_TIMEOUT", "disk busy", true);
        assert_eq!(err.rpc_code(), "IO_TIMEOUT");
        assert!(err.retryable());
        assert_eq!(err.safe_message(), "disk busy");
        assert_eq!(err.details_value(), None);
        assert_eq!(err.to_string(), "IO_TIMEOUT: disk busy");

        let fatal = AppError::infra("INTERNAL_ERROR", "corrupt json", false);
        assert_eq!(fatal.rpc_code(), "INTERNAL_ERROR");
        assert!(!fatal.retryable());
        assert_eq!(fatal.safe_message(), "corrupt json");
        assert_eq!(fatal.details_value(), None);
    }

    #[test]
    fn wire_variant_delegates_fields_and_optional_details() {
        let with_details = AppError::Wire {
            code: "RATE_LIMITED".to_string(),
            domain_code: Some("STORAGE_BUSY".to_string()),
            message: "slow down".to_string(),
            retryable: true,
            http_status: 429,
            details: Some(json!({ "retryAfterMs": 500 })),
        };
        assert_eq!(with_details.rpc_code(), "RATE_LIMITED");
        assert!(with_details.retryable());
        assert_eq!(with_details.safe_message(), "slow down");
        assert_eq!(
            with_details.details_value(),
            Some(json!({ "retryAfterMs": 500 }))
        );
        assert_eq!(with_details.to_string(), "RATE_LIMITED: slow down");

        let without_details = AppError::Wire {
            code: "BAD_REQUEST".to_string(),
            domain_code: None,
            message: "malformed".to_string(),
            retryable: false,
            http_status: 400,
            details: None,
        };
        assert_eq!(without_details.rpc_code(), "BAD_REQUEST");
        assert!(!without_details.retryable());
        assert_eq!(without_details.safe_message(), "malformed");
        assert_eq!(without_details.details_value(), None);
        assert_eq!(without_details.to_string(), "BAD_REQUEST: malformed");
    }
}
