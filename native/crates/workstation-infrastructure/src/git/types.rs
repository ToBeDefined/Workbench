//! 本地 Git 引擎请求/响应类型。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use workstation_protocol::{
    DiffFileEntry, RepoApplyToBaseResponse, RepoBranchInfo, RepoCommitResponse, RepoPushResponse,
};

/// `repo.commit` 引擎请求（message 已在 Port 层校验为非空）。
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

/// `repo.push` 引擎请求。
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
