//! GitOps 薄适配层：本地引擎再导出自 `workstation_infrastructure::git`；
//! GitHub 远端（gh CLI）解析与编排仍留在本模块。

mod github_comments;
pub use github_comments::*;
mod github_pr;
mod github_response;
#[cfg(test)]
mod tests;

pub use github_pr::*;
use github_response::*;

// 本地 Git 引擎（worktree/diff/index/commit/push/checkpoint）下沉到 infrastructure。
pub use workstation_infrastructure::git::{
    CommandRunner, GhCommandOutcome, GitCommandProfile, GitError, GitResult, GitTrustOptions,
    MAX_DIFF_FILE_BYTES, RepoDiffMode, TEST_GIT_SPAWN_COUNT, TokioCommandRunner,
    WorktreeInspection, WorktreeRemovalResult, checkpoint_ref_name, cleanup_checkpoint_dir,
    create_checkpoint_snapshot, create_worktree, create_worktree_from_tree, delete_checkpoint_ref,
    delete_checkpoint_refs, inspect_worktree, is_git_repo, is_git_repo_in_process,
    is_git_repo_with_runner, is_protected_branch_name, is_protected_path, parse_numstat_z,
    parse_porcelain_v2_status, parse_remote_provider, parse_remote_v, prune_worktrees,
    remove_worktree, remove_worktree_safe, repo_apply_to_base_with_options, repo_branch_info,
    repo_branch_info_with_runner, repo_commit, repo_commit_with_options, repo_commit_with_runner,
    repo_commit_with_runner_and_options, repo_diff, repo_diff_file, repo_diff_with_options,
    repo_discard, repo_discard_hunk, repo_push, repo_push_with_options, repo_push_with_runner,
    repo_push_with_runner_and_options, repo_read_file, repo_stage, repo_stage_hunk, repo_tree,
    repo_unstage, repo_unstage_hunk, resolve_default_target_branch, resolve_worktree_repo_root,
    restore_checkpoint_snapshot, run_git, run_git_with_env, run_git_with_profile,
    validate_branch_name_syntax, validate_branch_name_with_runner, validate_remote_name,
    validate_repo_rel_path, validate_single_file_hunk_patch,
};

use crate::types::*;
use serde_json::{Value, json};
// 测试经 `use super::*` 复用；GitHub 适配也可能用到 Path。
#[allow(unused_imports)]
use std::path::{Path, PathBuf};
#[allow(unused_imports)]
use std::process::Stdio;
#[allow(unused_imports)]
use tokio::process::Command;
