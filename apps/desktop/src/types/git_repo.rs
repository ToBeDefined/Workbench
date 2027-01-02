use super::null_to_default as nd;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiffFile {
    #[serde(default, deserialize_with = "nd")]
    pub path: String,
    #[serde(default, deserialize_with = "nd")]
    pub old_path: String,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
    #[serde(default, deserialize_with = "nd")]
    pub old_content: String,
    #[serde(default, deserialize_with = "nd")]
    pub new_content: String,
    #[serde(default)]
    pub additions: i64,
    #[serde(default)]
    pub deletions: i64,
    #[serde(default)]
    pub staged: bool,
    #[serde(default)]
    pub unstaged: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiffSummary {
    #[serde(default)]
    pub additions: i64,
    #[serde(default)]
    pub deletions: i64,
    #[serde(default)]
    pub files: i64,
    #[serde(default)]
    pub is_git_repo: bool,
    #[serde(default, deserialize_with = "nd")]
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DiffResponse {
    #[serde(default)]
    pub files: Vec<DiffFile>,
    #[serde(default, deserialize_with = "nd")]
    pub patch: String,
    #[serde(default)]
    pub summary: DiffSummary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RepoApplyToBaseResp {
    #[serde(default)]
    pub ok: bool,
    #[serde(default, deserialize_with = "nd")]
    pub task_id: String,
    #[serde(default, deserialize_with = "nd")]
    pub worktree_path: String,
    #[serde(default, deserialize_with = "nd")]
    pub base_path: String,
    #[serde(default)]
    pub applied_files: Vec<String>,
    #[serde(default)]
    pub untracked_files: Vec<String>,
    #[serde(default)]
    pub additions: i64,
    #[serde(default)]
    pub deletions: i64,
    #[serde(default)]
    pub worktree_kept: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyToBaseFeedback {
    Success {
        file_count: usize,
        additions: i64,
        deletions: i64,
        base_path: String,
        worktree_kept: bool,
    },
    Error {
        message: String,
        worktree_path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RepoEntry {
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default, deserialize_with = "nd")]
    pub path: String,
    #[serde(default)]
    pub is_dir: bool,
    #[serde(default)]
    pub size: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RepoTree {
    #[serde(default, deserialize_with = "nd")]
    pub cwd: String,
    #[serde(default, deserialize_with = "nd")]
    pub subdir: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub entries: Vec<RepoEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RepoFile {
    #[serde(default, deserialize_with = "nd")]
    pub path: String,
    #[serde(default, deserialize_with = "nd")]
    pub content: String,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub total_bytes: i64,
    #[serde(default)]
    pub lines: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MRItem {
    #[serde(default, alias = "number")]
    pub iid: i64,
    #[serde(default, deserialize_with = "nd")]
    pub title: String,
    #[serde(default, deserialize_with = "nd")]
    pub state: String,
    #[serde(default, deserialize_with = "nd")]
    pub source_branch: String,
    #[serde(default, deserialize_with = "nd")]
    pub target_branch: String,
    #[serde(default, deserialize_with = "nd")]
    pub web_url: String,
    #[serde(default, deserialize_with = "nd")]
    pub author: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default, deserialize_with = "nd")]
    pub description: String,
    #[serde(default, deserialize_with = "nd")]
    pub head_sha: String,
    #[serde(default, deserialize_with = "nd")]
    pub updated_at: String,
    #[serde(default, deserialize_with = "nd")]
    pub ci_status: String,
    #[serde(default)]
    pub checks_passed: i64,
    #[serde(default)]
    pub checks_failed: i64,
    #[serde(default)]
    pub checks_pending: i64,
    #[serde(default)]
    pub checks_total: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MRListResponse {
    #[serde(default, alias = "items", alias = "prs")]
    pub mrs: Vec<MRItem>,
    #[serde(default)]
    pub repo: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PrCheckItem {
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default, deserialize_with = "nd")]
    pub status: String,
    #[serde(default, deserialize_with = "nd")]
    pub raw_state: String,
    #[serde(default, deserialize_with = "nd")]
    pub workflow: String,
    #[serde(default, deserialize_with = "nd")]
    pub description: String,
    #[serde(default, deserialize_with = "nd")]
    pub link: String,
    #[serde(default, deserialize_with = "nd")]
    pub started_at: String,
    #[serde(default, deserialize_with = "nd")]
    pub completed_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PrChecksSummary {
    #[serde(default)]
    pub total: i64,
    #[serde(default)]
    pub passed: i64,
    #[serde(default)]
    pub failed: i64,
    #[serde(default)]
    pub pending: i64,
    #[serde(default, deserialize_with = "nd")]
    pub ci_status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PrChecksResponse {
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub checks: Vec<PrCheckItem>,
    #[serde(default)]
    pub summary: PrChecksSummary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PrCommentItem {
    #[serde(default, deserialize_with = "nd")]
    pub id: String,
    #[serde(default, deserialize_with = "nd")]
    pub kind: String,
    #[serde(default, deserialize_with = "nd")]
    pub author: String,
    #[serde(default, deserialize_with = "nd")]
    pub body: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub line: Option<i64>,
    #[serde(default, deserialize_with = "nd")]
    pub created_at: String,
    #[serde(default, deserialize_with = "nd")]
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PrCommentsResponse {
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub comments: Vec<PrCommentItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GitLabProject {
    #[serde(default)]
    pub id: i64,
    #[serde(default, deserialize_with = "nd")]
    pub name: String,
    #[serde(default, deserialize_with = "nd")]
    pub path_with_namespace: String,
    #[serde(default, deserialize_with = "nd")]
    pub web_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GitLabProjectsResponse {
    #[serde(default)]
    pub projects: Vec<GitLabProject>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GitLabConfig {
    #[serde(default, deserialize_with = "nd")]
    pub base_url: String,
    #[serde(default)]
    pub has_token: bool,
    #[serde(default, deserialize_with = "nd")]
    pub token_source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RepoBranchInfo {
    #[serde(default)]
    pub is_git_repo: bool,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub detached: bool,
    #[serde(default, deserialize_with = "nd")]
    pub default_target_branch: String,
    #[serde(default)]
    pub dirty_count: i64,
    #[serde(default)]
    pub staged_count: i64,
    #[serde(default)]
    pub unstaged_count: i64,
    #[serde(default)]
    pub ahead: i64,
    #[serde(default)]
    pub behind: i64,
    #[serde(default)]
    pub remote_name: Option<String>,
    #[serde(default)]
    pub remote_url: Option<String>,
    #[serde(default, deserialize_with = "nd")]
    pub provider: String,
    #[serde(default)]
    pub repo_slug: Option<String>,
    #[serde(default)]
    pub suggested_branch: Option<String>,
}
