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
