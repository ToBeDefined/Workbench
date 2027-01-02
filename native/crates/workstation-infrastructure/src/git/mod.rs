//! 本地 Git 引擎（worktree / diff / index / commit / push / checkpoint）。
//! 基于 `workstation-git-cmd` 硬化命令构建；远端 CodeHost（gh/GitLab）留在 server。

mod apply_base;
mod branch_metadata;
mod branch_push;
mod checkpoints;
mod diff;
mod diff_io;
mod error;
mod hunk_validation;
mod index_hunk;
mod paths;
mod tree_files;
mod types;
mod worktree;

pub use apply_base::*;
pub use branch_metadata::*;
pub use branch_push::*;
pub use checkpoints::*;
pub use diff::*;
pub use diff_io::*;
pub use error::{GitError, GitResult};
pub use hunk_validation::*;
pub use index_hunk::*;
pub use paths::{is_inside_server_home, read_workspace_file};
pub use tree_files::*;
pub use types::*;
pub use worktree::*;

// 子模块通过 `use super::*` 复用这些导入（与原 server/gitops 组织方式一致）。
#[allow(unused_imports)]
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;
pub use workstation_git_cmd::GitCommandProfile;
use workstation_git_cmd::HardenedGitCommand;

use error::{GitError as RpcError, GitResult as RpcResult};
// 类型已通过 `pub use types::*` 进入本模块命名空间；勿再 private use 以免遮蔽公开再导出。

use crate::util::new_id;
use workstation_application::driver_policy::has_sensitive_dir_component;
use workstation_domain::model::truncate_chars;

fn internal_err<E: std::fmt::Display>(e: E) -> RpcError {
    RpcError::internal(e.to_string())
}

/// 写操作本地信任开关（`repo.commit` / `repo.push`）；默认均为 false（严格硬化）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GitTrustOptions {
    pub allow_hooks: bool,
    pub allow_custom_ssh_command: bool,
}

pub(super) fn build_tokio_git_command(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    profile: GitCommandProfile,
) -> Command {
    let std_cmd = HardenedGitCommand::new(cwd, profile)
        .args(args)
        .envs(envs.iter().copied())
        .build_std();
    Command::from(std_cmd)
}

/// `gh` CLI 调用结果（供 server 侧 GitHub CodeHost 适配复用同一 CommandRunner）。
pub enum GhCommandOutcome {
    Output {
        success: bool,
        stdout: String,
        stderr: String,
    },
    NotFound,
    SpawnError(String),
    TimedOut,
}

#[allow(async_fn_in_trait)]
pub trait CommandRunner {
    async fn run_git_with_profile(
        &self,
        cwd: &Path,
        args: &[&str],
        envs: &[(&str, &str)],
        profile: GitCommandProfile,
        timeout_ms: u64,
    ) -> (i64, String, String);

    async fn run_git_with_env(
        &self,
        cwd: &Path,
        args: &[&str],
        envs: &[(&str, &str)],
        timeout_ms: u64,
    ) -> (i64, String, String) {
        self.run_git_with_profile(cwd, args, envs, GitCommandProfile::read_only(), timeout_ms)
            .await
    }

    async fn run_git(&self, cwd: &Path, args: &[&str], timeout_ms: u64) -> (i64, String, String) {
        self.run_git_with_env(cwd, args, &[], timeout_ms).await
    }

    async fn run_gh(&self, cwd: &Path, args: &[&str], timeout_ms: u64) -> GhCommandOutcome;

    async fn is_git_repo(&self, cwd: &Path) -> bool {
        let (code, _, _) = self
            .run_git(cwd, &["rev-parse", "--is-inside-work-tree"], 10_000)
            .await;
        code == 0
    }
}

pub struct TokioCommandRunner;

impl CommandRunner for TokioCommandRunner {
    async fn run_git_with_profile(
        &self,
        cwd: &Path,
        args: &[&str],
        envs: &[(&str, &str)],
        profile: GitCommandProfile,
        timeout_ms: u64,
    ) -> (i64, String, String) {
        // 始终尝试计数：仅在测试 task_local 作用域内生效，生产路径为零开销 miss。
        let _ = TEST_GIT_SPAWN_COUNT.try_with(|c| {
            c.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        let mut cmd = build_tokio_git_command(cwd, args, envs, profile);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let res =
            tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), cmd.output()).await;
        match res {
            Ok(Ok(out)) => (
                out.status.code().unwrap_or(-1) as i64,
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ),
            Ok(Err(e)) => (127, String::new(), e.to_string()),
            Err(_) => (-9, String::new(), "git command timed out".into()),
        }
    }

    async fn run_gh(&self, cwd: &Path, args: &[&str], timeout_ms: u64) -> GhCommandOutcome {
        let gh_bin = std::env::var("WORKSTATION_GH_BIN")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "gh".to_string());

        let mut cmd = Command::new(&gh_bin);
        cmd.current_dir(cwd)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GH_PROMPT_DISABLED", "1");

        match tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), cmd.output()).await
        {
            Ok(Ok(out)) => GhCommandOutcome::Output {
                success: out.status.success(),
                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            },
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => GhCommandOutcome::NotFound,
            Ok(Err(e)) => GhCommandOutcome::SpawnError(e.to_string()),
            Err(_) => GhCommandOutcome::TimedOut,
        }
    }

    async fn is_git_repo(&self, cwd: &Path) -> bool {
        let cwd = cwd.to_path_buf();
        tokio::task::spawn_blocking(move || is_git_repo_in_process(&cwd))
            .await
            .unwrap_or(false)
    }
}

pub async fn run_git(cwd: &Path, args: &[&str], timeout_ms: u64) -> (i64, String, String) {
    run_git_with_env(cwd, args, &[], timeout_ms).await
}

tokio::task_local! {
    /// 测试用 git 子进程计数；生产路径通过 try_with miss。
    pub static TEST_GIT_SPAWN_COUNT: std::sync::atomic::AtomicUsize;
}

pub async fn run_git_with_env(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    timeout_ms: u64,
) -> (i64, String, String) {
    TokioCommandRunner
        .run_git_with_env(cwd, args, envs, timeout_ms)
        .await
}

pub async fn run_git_with_profile(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    profile: GitCommandProfile,
    timeout_ms: u64,
) -> (i64, String, String) {
    TokioCommandRunner
        .run_git_with_profile(cwd, args, envs, profile, timeout_ms)
        .await
}
