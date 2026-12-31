use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

pub use workstation_domain::model::truncate_chars;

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

pub use workstation_protocol::{CheckpointRecord, GateChoice};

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

pub use workstation_protocol::event::EventEnvelope;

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
    #[serde(default)]
    pub staged: bool,
    #[serde(default)]
    pub unstaged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RepoBranchInfo {
    pub is_git_repo: bool,
    pub branch: Option<String>,
    pub detached: bool,
    pub default_target_branch: String,
    pub dirty_count: i64,
    pub staged_count: i64,
    pub unstaged_count: i64,
    pub ahead: i64,
    pub behind: i64,
    pub remote_name: Option<String>,
    pub remote_url: Option<String>,
    pub provider: String,
    pub repo_slug: Option<String>,
    pub suggested_branch: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RepoCommitRequest {
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub repo_path: Option<String>,
    pub message: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub stage_all: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RepoCommitResponse {
    pub ok: bool,
    pub branch: String,
    pub commit_sha: String,
    pub short_sha: String,
    pub message: String,
    pub created_branch: bool,
    pub committed_files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RepoPushRequest {
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub remote: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub force: Option<bool>,
    #[serde(default)]
    pub force_with_lease: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RepoPushResponse {
    pub ok: bool,
    pub remote: String,
    pub branch: String,
    pub upstream: String,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GithubCreateDraftPrRequest {
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub repo_path: Option<String>,
    pub source_branch: String,
    #[serde(default)]
    pub target_branch: Option<String>,
    pub title: String,
    #[serde(default, alias = "description")]
    pub body: Option<String>,
    #[serde(default)]
    pub draft: Option<bool>,
    #[serde(default)]
    pub auto_merge: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GithubCreateDraftPrResponse {
    pub number: Option<i64>,
    pub url: String,
    pub draft: bool,
    pub source_branch: String,
    pub target_branch: String,
    pub title: String,
    pub policy_note: String,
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
    pub domain_code: Option<String>,
    pub reason_code: Option<String>,
    pub retryable: bool,
    pub http_status: u16,
    pub details: Option<Box<Value>>,
}

impl RpcError {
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
    pub fn transient(code: &str, msg: impl std::fmt::Display) -> Self {
        let mut e = Self::new(code, msg);
        e.http_status = 503;
        e.retryable = true;
        e
    }
    pub fn storage_busy() -> Self {
        Self::from_domain(&workstation_domain::DomainError::StorageBusy { backoff_ms: 200 })
    }
    pub fn from_domain(d: &workstation_domain::DomainError) -> Self {
        let w = workstation_protocol::WireErrorPayload::from_domain(d);
        Self {
            code: w.code,
            domain_code: Some(w.domain_code),
            message: w.message,
            reason_code: w.reason_code,
            retryable: w.retryable,
            http_status: d.http_status(),
            details: w.details.map(Box::new),
        }
    }
    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(Box::new(details));
        self
    }
    pub fn with_reason(mut self, r: &str) -> Self {
        self.reason_code = Some(r.to_string());
        self
    }
    pub fn to_value(&self) -> Value {
        workstation_protocol::WireErrorPayload {
            code: self.code.clone(),
            domain_code: self
                .domain_code
                .clone()
                .unwrap_or_else(|| self.code.clone()),
            message: self.message.clone(),
            reason_code: self.reason_code.clone(),
            retryable: self.retryable,
            details: self.details.as_deref().cloned(),
        }
        .to_value()
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for RpcError {}

impl From<workstation_domain::DomainError> for RpcError {
    fn from(d: workstation_domain::DomainError) -> Self {
        Self::from_domain(&d)
    }
}

impl From<workstation_application::AppError> for RpcError {
    fn from(a: workstation_application::AppError) -> Self {
        match a {
            workstation_application::AppError::Domain(d) => Self::from_domain(&d),
            workstation_application::AppError::Infra {
                code,
                message,
                retryable,
            } => {
                let mut e = Self::new(&code, message);
                e.retryable = retryable;
                e.http_status = if code == "NOT_FOUND" {
                    404
                } else if code == "VERSION_CONFLICT" {
                    409
                } else if retryable {
                    503
                } else if code == "INTERNAL_ERROR" {
                    500
                } else {
                    400
                };
                e
            }
            workstation_application::AppError::Wire {
                code,
                domain_code,
                message,
                retryable,
                http_status,
                details,
            } => RpcError {
                code,
                domain_code,
                message,
                reason_code: None,
                retryable,
                http_status,
                details: details.map(Box::new),
            },
        }
    }
}

pub type RpcResult<T> = Result<T, RpcError>;

pub fn internal_err<E: std::fmt::Display>(e: E) -> RpcError {
    RpcError::internal(e.to_string())
}

pub fn export_json_schemas() -> Value {
    let mut map = serde_json::Map::new();
    fn insert_schema<T: JsonSchema>(map: &mut serde_json::Map<String, Value>, key: &str) {
        map.insert(
            key.to_string(),
            serde_json::to_value(schemars::schema_for!(T)).unwrap_or(Value::Null),
        );
    }
    insert_schema::<TaskRecord>(&mut map, "taskRecord");
    insert_schema::<RunRecord>(&mut map, "runRecord");
    insert_schema::<HypothesisRecord>(&mut map, "hypothesisRecord");
    insert_schema::<DecisionRecord>(&mut map, "decisionRecord");
    insert_schema::<WorkUnitRecord>(&mut map, "workUnitRecord");
    insert_schema::<VerificationRecord>(&mut map, "verificationRecord");
    insert_schema::<GateRecord>(&mut map, "gateRecord");
    insert_schema::<PoolSlot>(&mut map, "poolSlot");
    insert_schema::<DeviceLease>(&mut map, "deviceLease");
    insert_schema::<EventEnvelope>(&mut map, "eventEnvelope");
    insert_schema::<DiffFileEntry>(&mut map, "diffFileEntry");
    insert_schema::<RepoBranchInfo>(&mut map, "repoBranchInfo");
    insert_schema::<RepoCommitRequest>(&mut map, "repoCommitRequest");
    insert_schema::<RepoCommitResponse>(&mut map, "repoCommitResponse");
    insert_schema::<RepoPushRequest>(&mut map, "repoPushRequest");
    insert_schema::<RepoPushResponse>(&mut map, "repoPushResponse");
    insert_schema::<GithubCreateDraftPrRequest>(&mut map, "githubCreateDraftPrRequest");
    insert_schema::<GithubCreateDraftPrResponse>(&mut map, "githubCreateDraftPrResponse");
    insert_schema::<CapsulePreview>(&mut map, "capsulePreview");
    insert_schema::<LaunchRequest>(&mut map, "launchRequest");
    insert_schema::<PromptSubmitRequest>(&mut map, "promptSubmitRequest");
    insert_schema::<GateResolveRequest>(&mut map, "gateResolveRequest");
    insert_schema::<crate::mobile::MobileStep>(&mut map, "mobileStep");
    insert_schema::<crate::mobile::MobileVerifySpec>(&mut map, "mobileVerifySpec");
    insert_schema::<crate::mobile::MobileRunResult>(&mut map, "mobileRunResult");
    insert_schema::<crate::workflow::WorkflowNodeSpec>(&mut map, "workflowNodeSpec");
    insert_schema::<crate::workflow::WorkflowSpec>(&mut map, "workflowSpec");
    insert_schema::<crate::workflow_edit::GraphOp>(&mut map, "workflowGraphOp");
    insert_schema::<crate::workflow_validate::WorkflowValidation>(&mut map, "workflowValidation");
    insert_schema::<crate::workflow_validate::ValidationIssue>(&mut map, "validationIssue");
    insert_schema::<crate::workflow_validate::WorkflowStats>(&mut map, "workflowStats");
    insert_schema::<workstation_domain::DomainError>(&mut map, "domainError");
    insert_schema::<workstation_protocol::WireErrorPayload>(&mut map, "wireErrorPayload");
    insert_schema::<workstation_protocol::TaskDonePayload>(&mut map, "taskDonePayload");
    insert_schema::<workstation_protocol::FieldPatch<u64>>(&mut map, "fieldPatchTimeoutSec");
    insert_schema::<workstation_protocol::TemplateInput>(&mut map, "templateInput");
    insert_schema::<workstation_protocol::NodeViewDto>(&mut map, "nodeViewDto");
    insert_schema::<workstation_protocol::GetGraphResp>(&mut map, "getGraphResp");
    insert_schema::<workstation_protocol::ApplyGraphRequest>(&mut map, "applyGraphRequest");
    insert_schema::<workstation_protocol::WorkflowMutateRequest>(&mut map, "workflowMutateRequest");
    insert_schema::<workstation_protocol::WorkflowValidateRequest>(
        &mut map,
        "workflowValidateRequest",
    );
    insert_schema::<workstation_protocol::WorkflowDiffRequest>(&mut map, "workflowDiffRequest");
    insert_schema::<workstation_protocol::SaveLayoutRequest>(&mut map, "saveLayoutRequest");
    insert_schema::<workstation_protocol::SaveLayoutResponse>(&mut map, "saveLayoutResponse");
    insert_schema::<workstation_protocol::TemplateListQuery>(&mut map, "templateListQuery");
    insert_schema::<workstation_domain::MergeConflict>(&mut map, "mergeConflict");
    Value::Object(map)
}
