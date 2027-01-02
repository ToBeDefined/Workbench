//! Desktop wire DTOs and status helpers.
//!
//! Shared protocol DTOs are re-exported from `workstation-protocol`, and pure
//! desktop-core types/helpers (`DiffReviewComment`, `task_matches_filter`,
//! `is_terminal_task_status`) are re-exported from `workstation-desktop-core`.
//! Desktop-specific DTOs are split into cohesive submodules and re-exported at
//! this facade so callers keep stable `crate::types::*` imports.

mod git_repo;
mod mission;
mod resources;
mod status;
mod workflow;

pub use workstation_desktop_core::{
    DiffReviewComment, is_terminal_task_status, task_matches_filter,
};
pub use workstation_protocol::{
    CapabilityManifest, CheckpointRecord as Checkpoint, DecisionRecord, DeviceLease, DiffFileEntry,
    GateChoice, GateRecord, GetGraphResp, HypothesisRecord, NodeViewDto, PolicyRuleRecord,
    PoolSlot, RepoBranchInfo, TaskRecord, TaskSearchEventHit, TaskSearchResponse,
    TaskSearchTaskHit, ValidationIssue, VerificationRecord, WorkUnitRecord, WorkflowStats,
    WorkflowValidation,
};

pub use git_repo::{
    ApplyToBaseFeedback, DiffResponse, DiffSummary, GitLabConfig, GitLabProject,
    GitLabProjectsResponse, MRItem, MRListResponse, PrCheckItem, PrChecksResponse, PrChecksSummary,
    PrCommentItem, PrCommentsResponse, RepoApplyToBaseResp, RepoEntry, RepoFile, RepoTree,
};
pub use mission::{
    AttentionBlock, AttentionItem, Budget, LaunchResult, Mission, Overview, OverviewStats,
    PlanStep, PolicyRulesResp, SteerQueue, TaskSummary, TimelineItem,
};
pub use resources::{
    DoctorCheck, DoctorReport, InstructionFileItem, McpServerEntry, McpServerListResp,
    McpServerSummaryItem, MobileDevice, MobileDevicesResponse, MobileRun, MobileRunsResponse,
    MobileStepResult, Resources, SystemHealth, TaskCommandsResp, TaskInstructionsResp,
    WorktreeEntry,
};
pub use status::{status_label_zh, status_tone};
pub use workflow::{
    GraphHistoryResp, HistoryVersionItem, TemplateDetailResp, TemplateListResp,
    TemplateVersionsResp, WorkflowTemplateDetail, WorkflowTemplateSummary,
    WorkflowTemplateVersionMeta,
};
