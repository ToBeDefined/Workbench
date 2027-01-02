//! Desktop wire DTOs and status helpers.
//!
//! Shared protocol DTOs are re-exported from `workstation-protocol`, and pure
//! desktop-core types/helpers (`DiffReviewComment`, `null_to_default`,
//! `task_matches_filter`, `is_terminal_task_status`) are re-exported from
//! `workstation-desktop-core`. Desktop-specific wire-tolerant DTOs are split
//! into cohesive submodules and re-exported at this facade so callers keep
//! stable `crate::types::*` imports.

mod git_repo;
mod mission;
mod resources;
mod status;
mod workflow;

pub use workstation_desktop_core::{
    DiffReviewComment, is_terminal_task_status, null_to_default, task_matches_filter,
};
pub use workstation_protocol::{
    CapabilityManifest, CheckpointRecord as Checkpoint, GateChoice, TaskSearchEventHit,
    TaskSearchResponse, TaskSearchTaskHit, ValidationIssue, WorkflowStats, WorkflowValidation,
};

pub use git_repo::{
    ApplyToBaseFeedback, DiffFile, DiffResponse, DiffSummary, GitLabConfig, GitLabProject,
    GitLabProjectsResponse, MRItem, MRListResponse, PrCheckItem, PrChecksResponse, PrChecksSummary,
    PrCommentItem, PrCommentsResponse, RepoApplyToBaseResp, RepoBranchInfo, RepoEntry, RepoFile,
    RepoTree,
};
pub use mission::{
    AttentionBlock, AttentionItem, Budget, Decision, Gate, Hypothesis, LaunchResult, Mission,
    Overview, OverviewStats, PlanStep, PolicyRule, PolicyRulesResp, SteerQueue, TaskRecord,
    TaskSummary, TimelineItem, Verification, VerificationInner, WorkUnit,
};
pub use resources::{
    DeviceLease, DoctorCheck, DoctorReport, InstructionFileItem, McpServerEntry, McpServerListResp,
    McpServerSummaryItem, MobileDevice, MobileDevicesResponse, MobileRun, MobileRunsResponse,
    MobileStepResult, PoolSlot, Resources, SystemHealth, TaskCommandsResp, TaskInstructionsResp,
    WorktreeEntry,
};
pub use status::{status_label_zh, status_tone};
pub use workflow::{
    GraphHistoryResp, HistoryVersionItem, TemplateDetailResp, TemplateListResp,
    TemplateVersionsResp, WfGraphResp, WorkflowNode, WorkflowTemplateDetail,
    WorkflowTemplateSummary, WorkflowTemplateVersionMeta,
};
