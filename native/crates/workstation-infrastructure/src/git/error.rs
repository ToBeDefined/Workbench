//! 本地 Git 引擎错误类型（与 server `RpcError` 字段兼容，便于薄适配转换）。

use serde_json::Value;

#[derive(Debug, Clone)]
pub struct GitError {
    pub code: String,
    pub message: String,
    pub domain_code: Option<String>,
    pub reason_code: Option<String>,
    pub retryable: bool,
    pub http_status: u16,
    pub details: Option<Box<Value>>,
}

pub type GitResult<T> = Result<T, GitError>;

impl GitError {
    pub fn new(code: &str, msg: impl std::fmt::Display) -> Self {
        Self {
            code: code.to_string(),
            message: msg.to_string(),
            domain_code: None,
            reason_code: None,
            retryable: false,
            http_status: 400,
            details: None,
        }
    }

    pub fn invalid(msg: impl std::fmt::Display) -> Self {
        Self::new("INVALID_INPUT", msg)
    }

    pub fn not_found(msg: impl std::fmt::Display) -> Self {
        let mut e = Self::new("NOT_FOUND", msg);
        e.http_status = 404;
        e
    }

    pub fn conflict(code: &str, msg: impl std::fmt::Display) -> Self {
        let mut e = Self::new(code, msg);
        e.http_status = 409;
        e.retryable = code == "WORKSPACE_BUSY";
        e
    }

    pub fn forbidden(msg: impl std::fmt::Display) -> Self {
        let mut e = Self::new("POLICY_DENIED", msg);
        e.http_status = 403;
        e
    }

    pub fn internal(msg: impl std::fmt::Display) -> Self {
        let mut e = Self::new("INTERNAL_ERROR", msg);
        e.http_status = 500;
        e.retryable = false;
        e
    }

    pub fn with_reason(mut self, r: &str) -> Self {
        self.reason_code = Some(r.to_string());
        self
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(Box::new(details));
        self
    }
}

impl std::fmt::Display for GitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for GitError {}

impl From<GitError> for workstation_application::AppError {
    fn from(e: GitError) -> Self {
        workstation_application::AppError::Wire {
            code: e.code,
            domain_code: e.domain_code,
            message: e.message,
            reason_code: e.reason_code,
            retryable: e.retryable,
            http_status: e.http_status,
            details: e.details,
        }
    }
}
