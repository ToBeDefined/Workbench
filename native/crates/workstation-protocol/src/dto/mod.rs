mod code_host;
mod gate;
mod gitops;
mod launch;
mod task;
mod task_gate;
#[cfg(test)]
mod task_gate_tests;
mod workflow;
mod workflow_port;
mod workspace;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_port_tests;

pub use code_host::{
    CodeHostProjectItem, CreateDraftReviewResponse, GetReviewResponse, GithubCreateReviewResponse,
    GithubListReviewsResponse, GithubReviewItem, GitlabCreateReviewResponse,
    GitlabListReviewsResponse, GitlabReviewDetail, GitlabReviewSummary, ListProjectsResponse,
    ListReviewsResponse, ReviewCheckItem, ReviewChecksResponse, ReviewChecksSummary,
    ReviewCommentItem, ReviewCommentsResponse, ReviewDiffResponse, ReviewDiffSummary,
    TestConnectionResponse,
};
pub use gate::{CreateGateInput, GateChoice, GateRecord, GateResolveRequest, PolicyRuleRecord};
pub use gitops::{
    CreateDraftPrParams, GitHubPrListParams, GitHubPrQueryParams, GitlabConfigResponse,
    RepoApplyToBaseParams, RepoApplyToBaseResponse, RepoCommitParams, RepoCommitResponse,
    RepoDiffFileParams, RepoDiffParams, RepoDiffResponse, RepoDiffSummary, RepoDiscardResponse,
    RepoFileParams, RepoFileResponse, RepoHunkParams, RepoPathActionResponse, RepoPushParams,
    RepoPushResponse, RepoStageParams, RepoTreeEntry, RepoTreeParams, RepoTreeResponse,
};
pub use launch::{
    CapsuleInputs, LaunchRequest, LaunchTaskBundle, LaunchWorkflowNodeSeed, MissionSnapshot,
    OverviewSnapshot, TemplateSeedOwned, VerifiedAuthToken, WorkflowGraphSnapshot,
    WorkflowNodesSnapshot,
};
pub use task::{
    ArchiveFilter, CheckpointRecord, DecisionRecord, HypothesisRecord, PromptAttachment,
    QueuedSteerItem, RunRecord, TaskRecord, TaskSearchEventHit, TaskSearchResponse,
    TaskSearchTaskHit, VerificationRecord, WorkUnitRecord,
};
pub use task_gate::{
    ArchiveTaskResponse, ContextCommandEntry, ContextCommandsResponse, ContextInstructionFile,
    ContextInstructionsResponse, ContextMcpServer, ContextPreviewResponse, DeleteTaskResponse,
    ForkTaskResponse, GateListResponse, InterruptTurnResponse, ListCheckpointsResponse,
    MissionBinding, MissionBudget, MissionPlanItem, MissionResponse, MissionSteerQueue,
    OverviewPushPayload, PromptSubmitParams, PromptSubmitResponse, RewindTaskResponse,
    SwitchDriverResponse, TaskListCursor, TaskListParams, TaskListResponse, TaskStatusResponse,
    ThreadListItem, ThreadListResponse,
};
pub use workflow::{
    ApplyGraphRequest, GetGraphResp, NodeViewDto, NodeViewRuntime, SaveLayoutRequest,
    SaveLayoutResponse, TemplateInput, TemplateListQuery, ValidationIssue, WorkflowDiffRequest,
    WorkflowMutateRequest, WorkflowStats, WorkflowValidateRequest, WorkflowValidation,
    build_node_view_dto,
};
pub use workflow_port::{
    WorkflowArchiveTemplateResponse, WorkflowHistoryEntry, WorkflowHistoryResponse,
    WorkflowMutationResponse, WorkflowNodeSnapshotItem, WorkflowNodesSnapshotResponse,
    WorkflowTemplateDetail, WorkflowTemplateDetailResponse, WorkflowTemplateListResponse,
    WorkflowTemplateSummary, WorkflowTemplateVersionListResponse, WorkflowTemplateVersionMeta,
    WorkflowTemplateVersionResponse, WorkflowValidateResponse,
};
pub use workspace::{
    DeviceLease, DiffFileEntry, MobileRunResult, MobileStepResult, PoolSlot, PoolSlotReleaseCheck,
    RepoBranchInfo,
};

fn default_true() -> bool {
    true
}
