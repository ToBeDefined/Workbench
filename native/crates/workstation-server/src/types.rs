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

pub use workstation_application::policy::{action_digest, canonical_json, sha256_hex};

pub use workstation_domain::model::truncate_chars;

pub use workstation_protocol::{
    CheckpointRecord, DeviceLease, GateChoice, MobileRunResult, MobileStepResult, PolicyRuleRecord,
    PromptAttachment, TaskRecord, TaskSearchEventHit, TaskSearchResponse, TaskSearchTaskHit,
};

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_secret: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiline: Option<bool>,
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
pub struct WorktreeEntry {
    pub path: String,
    pub repo_root: Option<String>,
    pub task_id: Option<String>,
    pub task_title: Option<String>,
    pub task_status: Option<String>,
    pub orphan: bool,
    pub exists: bool,
    pub dirty_count: i64,
    pub untracked_count: i64,
    pub ahead_of_repo_head: i64,
    pub clean: bool,
    pub branch: Option<String>,
    pub detached: bool,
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
pub struct RepoApplyToBaseRequest {
    #[serde(alias = "id")]
    pub task_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RepoApplyToBaseResponse {
    pub ok: bool,
    pub task_id: String,
    pub worktree_path: String,
    pub base_path: String,
    pub applied_files: Vec<String>,
    pub untracked_files: Vec<String>,
    pub additions: i64,
    pub deletions: i64,
    pub worktree_kept: bool,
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

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "camelCase")]
pub struct GithubPrItem {
    pub iid: i64,
    pub number: i64,
    pub title: String,
    pub state: String,
    pub source_branch: String,
    pub target_branch: String,
    pub web_url: String,
    pub author: String,
    pub draft: bool,
    pub description: String,
    pub head_sha: String,
    pub updated_at: String,
    pub ci_status: String,
    pub checks_passed: i64,
    pub checks_failed: i64,
    pub checks_pending: i64,
    pub checks_total: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GithubListPrsResponse {
    pub prs: Vec<GithubPrItem>,
    pub repo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "camelCase")]
pub struct GithubPrCheckItem {
    pub name: String,
    pub status: String,
    pub raw_state: String,
    pub workflow: String,
    pub description: String,
    pub link: String,
    pub started_at: String,
    pub completed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "camelCase")]
pub struct GithubPrChecksSummary {
    pub total: i64,
    pub passed: i64,
    pub failed: i64,
    pub pending: i64,
    pub ci_status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GithubPrChecksResponse {
    pub number: i64,
    pub checks: Vec<GithubPrCheckItem>,
    pub summary: GithubPrChecksSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "camelCase")]
pub struct GithubPrCommentItem {
    pub id: String,
    pub kind: String,
    pub author: String,
    pub body: String,
    pub path: Option<String>,
    pub line: Option<i64>,
    pub created_at: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GithubPrCommentsResponse {
    pub number: i64,
    pub comments: Vec<GithubPrCommentItem>,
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
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub mobile: Option<workstation_domain::MobileVerifySpec>,
    #[serde(default)]
    pub workflow_spec: Option<serde_json::Value>,
    #[serde(default)]
    pub template_id: Option<String>,
    #[serde(default)]
    pub mcp_servers: Vec<Value>,
    #[serde(default)]
    pub template_version: Option<i64>,
    #[serde(default)]
    pub workflow_layout: Option<serde_json::Value>,
    #[serde(default)]
    pub attachments: Vec<PromptAttachment>,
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
    #[serde(default)]
    pub attachments: Vec<PromptAttachment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedSteerItem {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<PromptAttachment>,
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
    pub(crate) fn with_reason(mut self, r: &str) -> Self {
        self.reason_code = Some(r.to_string());
        self
    }
    pub(crate) fn with_details(mut self, details: Value) -> Self {
        self.details = Some(Box::new(details));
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
                reason_code,
                retryable,
                http_status,
                details,
            } => RpcError {
                code,
                domain_code,
                message,
                reason_code,
                retryable,
                http_status,
                details,
            },
        }
    }
}

pub type RpcResult<T> = Result<T, RpcError>;

pub(crate) fn internal_err<E: std::fmt::Display>(e: E) -> RpcError {
    RpcError::internal(e.to_string())
}

pub fn export_json_schemas() -> Value {
    let mut map = serde_json::Map::new();
    let mut add = |key: &str, schema: schemars::schema::RootSchema| {
        map.insert(
            key.to_string(),
            serde_json::to_value(schema).unwrap_or(Value::Null),
        );
    };
    add("taskRecord", schemars::schema_for!(TaskRecord));
    add("runRecord", schemars::schema_for!(RunRecord));
    add("hypothesisRecord", schemars::schema_for!(HypothesisRecord));
    add("decisionRecord", schemars::schema_for!(DecisionRecord));
    add("workUnitRecord", schemars::schema_for!(WorkUnitRecord));
    add(
        "verificationRecord",
        schemars::schema_for!(VerificationRecord),
    );
    add("gateRecord", schemars::schema_for!(GateRecord));
    add("policyRuleRecord", schemars::schema_for!(PolicyRuleRecord));
    add(
        "mcpServerView",
        schemars::schema_for!(crate::mcp::McpServerView),
    );
    add(
        "mcpServerSummary",
        schemars::schema_for!(crate::mcp::McpServerSummary),
    );
    add(
        "instructionFileEntry",
        schemars::schema_for!(crate::mcp::InstructionFileEntry),
    );
    add(
        "slashCommandEntry",
        schemars::schema_for!(crate::mcp::SlashCommandEntry),
    );
    add("poolSlot", schemars::schema_for!(PoolSlot));
    add("deviceLease", schemars::schema_for!(DeviceLease));
    add("worktreeEntry", schemars::schema_for!(WorktreeEntry));
    add("eventEnvelope", schemars::schema_for!(EventEnvelope));
    add("diffFileEntry", schemars::schema_for!(DiffFileEntry));
    add("repoBranchInfo", schemars::schema_for!(RepoBranchInfo));
    add(
        "repoCommitRequest",
        schemars::schema_for!(RepoCommitRequest),
    );
    add(
        "repoCommitResponse",
        schemars::schema_for!(RepoCommitResponse),
    );
    add("repoPushRequest", schemars::schema_for!(RepoPushRequest));
    add("repoPushResponse", schemars::schema_for!(RepoPushResponse));
    add(
        "repoApplyToBaseRequest",
        schemars::schema_for!(RepoApplyToBaseRequest),
    );
    add(
        "repoApplyToBaseResponse",
        schemars::schema_for!(RepoApplyToBaseResponse),
    );
    add(
        "githubCreateDraftPrRequest",
        schemars::schema_for!(GithubCreateDraftPrRequest),
    );
    add(
        "githubCreateDraftPrResponse",
        schemars::schema_for!(GithubCreateDraftPrResponse),
    );
    add("capsulePreview", schemars::schema_for!(CapsulePreview));
    add("launchRequest", schemars::schema_for!(LaunchRequest));
    add(
        "promptSubmitRequest",
        schemars::schema_for!(PromptSubmitRequest),
    );
    add(
        "gateResolveRequest",
        schemars::schema_for!(GateResolveRequest),
    );
    add(
        "mobileStep",
        schemars::schema_for!(workstation_domain::MobileStep),
    );
    add(
        "mobileVerifySpec",
        schemars::schema_for!(workstation_domain::MobileVerifySpec),
    );
    add(
        "mobileRunResult",
        schemars::schema_for!(workstation_protocol::MobileRunResult),
    );
    add(
        "workflowNodeSpec",
        schemars::schema_for!(crate::workflow::WorkflowNodeSpec),
    );
    add(
        "workflowSpec",
        schemars::schema_for!(crate::workflow::WorkflowSpec),
    );
    add(
        "workflowGraphOp",
        schemars::schema_for!(crate::workflow_edit::GraphOp),
    );
    add(
        "workflowValidation",
        schemars::schema_for!(crate::workflow_validate::WorkflowValidation),
    );
    add(
        "validationIssue",
        schemars::schema_for!(crate::workflow_validate::ValidationIssue),
    );
    add(
        "workflowStats",
        schemars::schema_for!(crate::workflow_validate::WorkflowStats),
    );
    add(
        "domainError",
        schemars::schema_for!(workstation_domain::DomainError),
    );
    add(
        "wireErrorPayload",
        schemars::schema_for!(workstation_protocol::WireErrorPayload),
    );
    add(
        "taskDonePayload",
        schemars::schema_for!(workstation_protocol::TaskDonePayload),
    );
    add(
        "fieldPatchTimeoutSec",
        schemars::schema_for!(workstation_protocol::FieldPatch<u64>),
    );
    add(
        "templateInput",
        schemars::schema_for!(workstation_protocol::TemplateInput),
    );
    add(
        "nodeViewDto",
        schemars::schema_for!(workstation_protocol::NodeViewDto),
    );
    add(
        "getGraphResp",
        schemars::schema_for!(workstation_protocol::GetGraphResp),
    );
    add(
        "applyGraphRequest",
        schemars::schema_for!(workstation_protocol::ApplyGraphRequest),
    );
    add(
        "workflowMutateRequest",
        schemars::schema_for!(workstation_protocol::WorkflowMutateRequest),
    );
    add(
        "workflowValidateRequest",
        schemars::schema_for!(workstation_protocol::WorkflowValidateRequest),
    );
    add(
        "workflowDiffRequest",
        schemars::schema_for!(workstation_protocol::WorkflowDiffRequest),
    );
    add(
        "saveLayoutRequest",
        schemars::schema_for!(workstation_protocol::SaveLayoutRequest),
    );
    add(
        "saveLayoutResponse",
        schemars::schema_for!(workstation_protocol::SaveLayoutResponse),
    );
    add(
        "templateListQuery",
        schemars::schema_for!(workstation_protocol::TemplateListQuery),
    );
    add(
        "mergeConflict",
        schemars::schema_for!(workstation_domain::MergeConflict),
    );
    add(
        "capabilityManifest",
        schemars::schema_for!(workstation_protocol::CapabilityManifest),
    );
    add(
        "capabilityDescriptor",
        schemars::schema_for!(workstation_protocol::CapabilityDescriptor),
    );
    add(
        "driverDescriptor",
        schemars::schema_for!(workstation_protocol::DriverDescriptor),
    );
    Value::Object(map)
}
