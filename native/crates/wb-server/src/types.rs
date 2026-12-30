use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use schemars::JsonSchema;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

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
                    .map(|k| format!("{}:{}", serde_json::to_string(k).unwrap_or_default(), canon(&map[k])))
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

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let out: String = s.chars().take(max_chars).collect();
    format!("{}…", out)
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecord {
    pub id: String,
    pub title: String,
    pub objective: String,
    pub status: String,
    pub mode: String,
    pub driver_kind: String,
    pub cwd: String,
    pub effective_cwd: String,
    pub workspace_mode: String,
    pub isolation_mode: String,
    pub autonomy_profile: String,
    pub verify_commands: Vec<String>,
    pub protected_paths: Vec<String>,
    pub budget_usd: Option<f64>,
    pub spent_usd: f64,
    pub attempt: i64,
    pub max_attempts: i64,
    pub thread_id: Option<String>,
    pub active_run_id: Option<String>,
    pub pool_slot_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub last_seq: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub failure_sig: String,
    pub repeat_fail_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    pub id: String,
    pub task_id: String,
    pub attempt: i64,
    pub kind: String,
    pub status: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub exit_code: Option<i64>,
    pub failure_sig: String,
    pub verify_status: Option<String>,
    pub tree_hash: String,
    pub cost_usd: f64,
    pub tokens: i64,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HypothesisRecord {
    pub id: String,
    pub task_id: String,
    pub statement: String,
    pub status: String,
    pub evidence: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionRecord {
    pub id: String,
    pub task_id: String,
    pub title: String,
    pub rationale: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkUnitRecord {
    pub id: String,
    pub task_id: String,
    pub title: String,
    pub status: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VerificationRecord {
    pub id: String,
    pub task_id: String,
    pub run_id: Option<String>,
    pub attempt: i64,
    pub status: String,
    pub commands: Vec<String>,
    pub tree_hash: String,
    pub baseline_tree_hash: String,
    pub protected_violations: Vec<String>,
    pub log_digest: Value,
    pub log_artifact_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateChoice {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateRecord {
    pub id: String,
    pub task_id: Option<String>,
    pub kind: String,
    pub status: String,
    pub title: String,
    pub summary: String,
    pub risk_class: String,
    pub action_digest: String,
    pub choices: Vec<GateChoice>,
    pub recommended: Option<String>,
    pub revision: i64,
    pub choice: Option<String>,
    pub created_at: i64,
    pub resolved_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PoolSlot {
    pub id: String,
    pub root_path: String,
    pub label: String,
    pub state: String,
    pub holder_task_id: Option<String>,
    pub lease_expires_at: Option<i64>,
    pub project_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLease {
    pub device_id: String,
    pub platform: String,
    pub name: String,
    pub state: String,
    pub holder_task_id: Option<String>,
    pub lease_expires_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EventEnvelope {
    pub seq: i64,
    pub task_seq: i64,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub kind: String,
    pub ts: i64,
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiffFileEntry {
    pub path: String,
    pub old_path: Option<String>,
    pub status: String,
    pub old_content: String,
    pub new_content: String,
    pub additions: i64,
    pub deletions: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CapsulePreview {
    pub thread_id: String,
    pub from_driver: String,
    pub target_driver_kind: String,
    pub estimated_tokens: i64,
    pub omitted_count: i64,
    pub summary_markdown: String,
    pub capsule: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LaunchRequest {
    pub goal: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub driver_kind: Option<String>,
    #[serde(default)]
    pub isolation_mode: Option<String>,
    #[serde(default)]
    pub autonomy_profile: Option<String>,
    #[serde(default)]
    pub verify_commands: Vec<String>,
    #[serde(default)]
    pub protected_paths: Vec<String>,
    #[serde(default)]
    pub acceptance_contract: Option<Value>,
    #[serde(default)]
    pub budget_usd: Option<f64>,
    #[serde(default)]
    pub max_attempts: Option<i64>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default = "default_true")]
    pub auto_start: bool,
    #[serde(default)]
    pub parent_task_id: Option<String>,
    #[serde(default)]
    pub pool_slot_id: Option<String>,
    #[serde(default)]
    pub driver_command: Option<String>,
    #[serde(default)]
    pub mobile: Option<crate::mobile::MobileVerifySpec>,
    #[serde(default)]
    pub workflow_spec: Option<serde_json::Value>,
    #[serde(default)]
    pub template_id: Option<String>,
    #[serde(default)]
    pub template_version: Option<i64>,
    #[serde(default)]
    pub workflow_layout: Option<serde_json::Value>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PromptSubmitRequest {
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    pub text: String,
    #[serde(default = "default_auto")]
    pub mode: String,
}

fn default_auto() -> String {
    "auto".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateResolveRequest {
    pub gate_id: String,
    pub choice: String,
    #[serde(default, alias = "inputText", alias = "value", alias = "text")]
    pub note: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<i64>,
    #[serde(default)]
    pub action_digest: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RpcError {
    pub code: String,
    pub message: String,
    pub reason_code: Option<String>,
    pub retryable: bool,
    pub http_status: u16,
}

impl RpcError {
    pub fn new(code: &str, msg: impl std::fmt::Display) -> Self {
        Self {
            code: code.to_string(),
            message: msg.to_string(),
            reason_code: None,
            retryable: false,
            http_status: 400,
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
        e.retryable = true;
        e
    }
    pub fn with_reason(mut self, r: &str) -> Self {
        self.reason_code = Some(r.to_string());
        self
    }
    pub fn to_value(&self) -> Value {
        json!({
            "code": self.code,
            "domainCode": self.code,
            "message": self.message,
            "reasonCode": self.reason_code,
            "retryable": self.retryable,
        })
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for RpcError {}

pub type RpcResult<T> = Result<T, RpcError>;

pub fn internal_err<E: std::fmt::Display>(e: E) -> RpcError {
    RpcError::internal(e.to_string())
}

pub fn export_json_schemas() -> Value {
    json!({
        "taskRecord": serde_json::to_value(schemars::schema_for!(TaskRecord)).unwrap_or(Value::Null),
        "runRecord": serde_json::to_value(schemars::schema_for!(RunRecord)).unwrap_or(Value::Null),
        "hypothesisRecord": serde_json::to_value(schemars::schema_for!(HypothesisRecord)).unwrap_or(Value::Null),
        "decisionRecord": serde_json::to_value(schemars::schema_for!(DecisionRecord)).unwrap_or(Value::Null),
        "workUnitRecord": serde_json::to_value(schemars::schema_for!(WorkUnitRecord)).unwrap_or(Value::Null),
        "verificationRecord": serde_json::to_value(schemars::schema_for!(VerificationRecord)).unwrap_or(Value::Null),
        "gateRecord": serde_json::to_value(schemars::schema_for!(GateRecord)).unwrap_or(Value::Null),
        "poolSlot": serde_json::to_value(schemars::schema_for!(PoolSlot)).unwrap_or(Value::Null),
        "deviceLease": serde_json::to_value(schemars::schema_for!(DeviceLease)).unwrap_or(Value::Null),
        "eventEnvelope": serde_json::to_value(schemars::schema_for!(EventEnvelope)).unwrap_or(Value::Null),
        "diffFileEntry": serde_json::to_value(schemars::schema_for!(DiffFileEntry)).unwrap_or(Value::Null),
        "capsulePreview": serde_json::to_value(schemars::schema_for!(CapsulePreview)).unwrap_or(Value::Null),
        "launchRequest": serde_json::to_value(schemars::schema_for!(LaunchRequest)).unwrap_or(Value::Null),
        "promptSubmitRequest": serde_json::to_value(schemars::schema_for!(PromptSubmitRequest)).unwrap_or(Value::Null),
        "gateResolveRequest": serde_json::to_value(schemars::schema_for!(GateResolveRequest)).unwrap_or(Value::Null),
        "mobileStep": serde_json::to_value(schemars::schema_for!(crate::mobile::MobileStep)).unwrap_or(Value::Null),
        "mobileVerifySpec": serde_json::to_value(schemars::schema_for!(crate::mobile::MobileVerifySpec)).unwrap_or(Value::Null),
        "mobileRunResult": serde_json::to_value(schemars::schema_for!(crate::mobile::MobileRunResult)).unwrap_or(Value::Null),
        "workflowNodeSpec": serde_json::to_value(schemars::schema_for!(crate::workflow::WorkflowNodeSpec)).unwrap_or(Value::Null),
        "workflowSpec": serde_json::to_value(schemars::schema_for!(crate::workflow::WorkflowSpec)).unwrap_or(Value::Null),
        "workflowGraphOp": serde_json::to_value(schemars::schema_for!(crate::workflow_edit::GraphOp)).unwrap_or(Value::Null),
        "workflowValidation": serde_json::to_value(schemars::schema_for!(crate::workflow_validate::WorkflowValidation)).unwrap_or(Value::Null),
        "validationIssue": serde_json::to_value(schemars::schema_for!(crate::workflow_validate::ValidationIssue)).unwrap_or(Value::Null),
        "workflowStats": serde_json::to_value(schemars::schema_for!(crate::workflow_validate::WorkflowStats)).unwrap_or(Value::Null),
    })
}
