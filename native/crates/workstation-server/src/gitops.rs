use crate::types::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;
use workstation_git_cmd::{GitCommandProfile, HardenedGitCommand};

/// Local trust opt-ins for write Git operations (`repo.commit` and `repo.push`).
/// Both default to `false` (strict hardening).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GitTrustOptions {
    pub allow_hooks: bool,
    pub allow_custom_ssh_command: bool,
}

fn build_tokio_git_command(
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

enum GhCommandOutcome {
    Output {
        success: bool,
        stdout: String,
        stderr: String,
    },
    NotFound,
    SpawnError(String),
    TimedOut,
}

trait CommandRunner {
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

struct TokioCommandRunner;

impl CommandRunner for TokioCommandRunner {
    async fn run_git_with_profile(
        &self,
        cwd: &Path,
        args: &[&str],
        envs: &[(&str, &str)],
        profile: GitCommandProfile,
        timeout_ms: u64,
    ) -> (i64, String, String) {
        #[cfg(test)]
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

#[cfg(test)]
tokio::task_local! {
    static TEST_GIT_SPAWN_COUNT: std::sync::atomic::AtomicUsize;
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

pub fn checkpoint_ref_name(task_id: &str, run_id: &str) -> String {
    format!(
        "refs/workbench/checkpoints/{}/{}",
        sanitize_ref_segment(task_id),
        sanitize_ref_segment(run_id)
    )
}

fn sanitize_ref_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('.');
    if trimmed.is_empty() {
        "unknown".into()
    } else {
        trimmed.to_string()
    }
}

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn resolve_repo_root(cwd: &Path) -> RpcResult<PathBuf> {
    let (code, out, err) = run_git(cwd, &["rev-parse", "--show-toplevel"], 10_000).await;
    if code != 0 || out.trim().is_empty() {
        return Err(RpcError::new(
            "WORKSPACE_ERROR",
            format!("git rev-parse --show-toplevel failed: {}", err.trim()),
        ));
    }
    Ok(PathBuf::from(out.trim()))
}

fn is_protected_build_or_meta_path(rel: &str) -> bool {
    let norm = rel.trim_start_matches("./").replace('\\', "/");
    if norm.is_empty() || norm.starts_with('/') || norm.split('/').any(|s| s == "..") {
        return true;
    }
    let first = norm.split('/').next().unwrap_or("");
    matches!(
        first,
        ".git" | "target" | "node_modules" | ".workstation" | ".workbench"
    )
}

/// Captures a shadow-tree snapshot of the current working tree using an isolated temporary
/// `GIT_INDEX_FILE` under `<home>/checkpoints/<task_id>/` and pins it under
/// `refs/workbench/checkpoints/<task_id>/<run_id>`.
/// Returns `Ok(None)` if `cwd` is not inside a Git repository.
pub async fn create_checkpoint_snapshot(
    cwd: &Path,
    home: &Path,
    task_id: &str,
    run_id: &str,
) -> RpcResult<Option<(String, String)>> {
    if !is_git_repo(cwd).await {
        return Ok(None);
    }
    let repo_root = resolve_repo_root(cwd).await?;
    let cp_dir = home.join("checkpoints").join(sanitize_ref_segment(task_id));
    std::fs::create_dir_all(&cp_dir).map_err(RpcError::internal)?;

    let idx_path = cp_dir.join(format!(
        "{}-{}.index",
        sanitize_ref_segment(run_id),
        new_id("idx")
    ));
    let _ = std::fs::remove_file(&idx_path);
    let _guard = TempFileGuard(idx_path.clone());
    let idx_str = idx_path.to_string_lossy().into_owned();
    let envs = [("GIT_INDEX_FILE", idx_str.as_str())];

    let (code, _out, err) = run_git_with_env(
        &repo_root,
        &[
            "add",
            "-A",
            "--",
            ".",
            ":(exclude)target",
            ":(exclude)node_modules",
            ":(exclude).workstation",
            ":(exclude).workbench",
        ],
        &envs,
        60_000,
    )
    .await;
    if code != 0 {
        return Err(RpcError::new(
            "CHECKPOINT_ERROR",
            format!("git add -A failed: {}", err.trim()),
        ));
    }

    let (code, tree_out, err) = run_git_with_env(&repo_root, &["write-tree"], &envs, 30_000).await;
    if code != 0 {
        return Err(RpcError::new(
            "CHECKPOINT_ERROR",
            format!("git write-tree failed: {}", err.trim()),
        ));
    }
    let tree_oid = tree_out.trim().to_string();
    if tree_oid.is_empty() {
        return Err(RpcError::new(
            "CHECKPOINT_ERROR",
            "git write-tree returned empty tree oid",
        ));
    }

    let ref_name = checkpoint_ref_name(task_id, run_id);
    let (code, _out, err) =
        run_git(&repo_root, &["update-ref", &ref_name, &tree_oid], 15_000).await;
    if code != 0 {
        return Err(RpcError::new(
            "CHECKPOINT_ERROR",
            format!("git update-ref failed: {}", err.trim()),
        ));
    }

    Ok(Some((tree_oid, ref_name)))
}

/// Restores the working tree to `tree_oid` using an isolated temporary `GIT_INDEX_FILE`
/// under `<home>/checkpoints/<task_id>/` without touching `HEAD`, branches, stash, or `.git/index`.
/// Removes files created after the checkpoint while respecting ignored and build directories.
pub async fn restore_checkpoint_snapshot(
    cwd: &Path,
    home: &Path,
    task_id: &str,
    tree_oid: &str,
) -> RpcResult<Vec<String>> {
    if !is_git_repo(cwd).await {
        return Err(
            RpcError::invalid("workspace is not a git repository").with_reason("not_git_repo")
        );
    }
    let repo_root = resolve_repo_root(cwd).await?;

    let (code, kind_out, err) = run_git(&repo_root, &["cat-file", "-t", tree_oid], 10_000).await;
    if code != 0 || kind_out.trim() != "tree" {
        return Err(RpcError::not_found(format!(
            "checkpoint tree object not found: {}",
            err.trim()
        )));
    }

    let cp_dir = home.join("checkpoints").join(sanitize_ref_segment(task_id));
    std::fs::create_dir_all(&cp_dir).map_err(RpcError::internal)?;

    let idx_path = cp_dir.join(format!("restore-{}.index", new_id("idx")));
    let _ = std::fs::remove_file(&idx_path);
    let _guard = TempFileGuard(idx_path.clone());
    let idx_str = idx_path.to_string_lossy().into_owned();
    let envs = [("GIT_INDEX_FILE", idx_str.as_str())];

    let (code, _out, err) =
        run_git_with_env(&repo_root, &["read-tree", tree_oid], &envs, 30_000).await;
    if code != 0 {
        return Err(RpcError::new(
            "REWIND_ERROR",
            format!("git read-tree failed: {}", err.trim()),
        ));
    }

    // Files present in the worktree that are NOT in the target tree and NOT gitignored
    let (code, others_out, err) = run_git_with_env(
        &repo_root,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        &envs,
        30_000,
    )
    .await;
    if code != 0 {
        return Err(RpcError::new(
            "REWIND_ERROR",
            format!("git ls-files failed: {}", err.trim()),
        ));
    }

    let mut removed = Vec::new();
    for rel in others_out.split('\0').filter(|s| !s.is_empty()) {
        if is_protected_build_or_meta_path(rel) {
            continue;
        }
        let full = repo_root.join(rel);
        if full.symlink_metadata().is_ok() {
            let res = if full.is_dir()
                && !full
                    .symlink_metadata()
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false)
            {
                std::fs::remove_dir_all(&full)
            } else {
                std::fs::remove_file(&full)
            };
            if res.is_ok() {
                removed.push(rel.to_string());
                // Prune any newly emptied parent directories up to repo_root
                let mut parent = full.parent();
                while let Some(dir) = parent {
                    if dir == repo_root || !dir.starts_with(&repo_root) {
                        break;
                    }
                    if std::fs::remove_dir(dir).is_err() {
                        break;
                    }
                    parent = dir.parent();
                }
            }
        }
    }

    let (code, _out, err) =
        run_git_with_env(&repo_root, &["checkout-index", "-a", "-f"], &envs, 60_000).await;
    if code != 0 {
        return Err(RpcError::new(
            "REWIND_ERROR",
            format!("git checkout-index failed: {}", err.trim()),
        ));
    }

    Ok(removed)
}

const CHECKPOINT_REF_DELETE_BATCH_SIZE: usize = 500;
const CHECKPOINT_REF_DELETE_TIMEOUT_MS: u64 = 30_000;

async fn batch_delete_refs_stdin(cwd: &Path, refs: &[&str], timeout_ms: u64) -> bool {
    use tokio::io::AsyncWriteExt;

    if refs.is_empty() {
        return true;
    }
    if refs
        .iter()
        .any(|r| r.contains('\n') || r.contains('\r') || r.contains('\0'))
    {
        return false;
    }

    let mut cmd = build_tokio_git_command(
        cwd,
        &["update-ref", "--stdin"],
        &[],
        GitCommandProfile::read_only(),
    );
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let Some(mut stdin) = child.stdin.take() else {
        return false;
    };

    let mut input = Vec::with_capacity(refs.iter().map(|r| r.len() + 8).sum());
    for ref_name in refs {
        input.extend_from_slice(b"delete ");
        input.extend_from_slice(ref_name.as_bytes());
        input.push(b'\n');
    }

    let fut = async move {
        let write_ok = stdin.write_all(&input).await.is_ok();
        let _ = stdin.shutdown().await;
        drop(stdin);
        let status_ok = child.wait().await.map(|s| s.success()).unwrap_or(false);
        write_ok && status_ok
    };

    tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), fut)
        .await
        .unwrap_or(false)
}

pub async fn delete_checkpoint_refs(cwd: &Path, ref_names: &[&str]) {
    let mut seen = std::collections::HashSet::with_capacity(ref_names.len());
    let mut unique_refs = Vec::with_capacity(ref_names.len());
    for &ref_name in ref_names {
        if !ref_name.is_empty() && seen.insert(ref_name) {
            unique_refs.push(ref_name);
        }
    }
    if unique_refs.is_empty() || !is_git_repo(cwd).await {
        return;
    }

    for chunk in unique_refs.chunks(CHECKPOINT_REF_DELETE_BATCH_SIZE) {
        if !batch_delete_refs_stdin(cwd, chunk, CHECKPOINT_REF_DELETE_TIMEOUT_MS).await {
            for &ref_name in chunk {
                let _ = run_git(cwd, &["update-ref", "-d", ref_name], 10_000).await;
            }
        }
    }
}

pub async fn delete_checkpoint_ref(cwd: &Path, ref_name: &str) {
    delete_checkpoint_refs(cwd, &[ref_name]).await;
}

pub fn cleanup_checkpoint_dir(home: &Path, task_id: &str) {
    let dir = home.join("checkpoints").join(sanitize_ref_segment(task_id));
    if dir.exists() {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

const MAX_GITDIR_FILE_BYTES: u64 = 64 * 1024;

fn is_valid_git_dir(git_dir: &Path) -> bool {
    git_dir.is_dir() && git_dir.join("HEAD").is_file()
}

fn parse_gitdir_file(dot_git_file: &Path, parent_dir: &Path) -> Option<PathBuf> {
    let meta = std::fs::metadata(dot_git_file).ok()?;
    if !meta.is_file() || meta.len() > MAX_GITDIR_FILE_BYTES {
        return None;
    }
    let content = std::fs::read_to_string(dot_git_file).ok()?;
    let first_line = content.lines().next()?;
    let raw_target = first_line.strip_prefix("gitdir:")?.trim();
    if raw_target.is_empty() {
        return None;
    }
    let target_path = Path::new(raw_target);
    if target_path.is_absolute() {
        Some(target_path.to_path_buf())
    } else {
        Some(parent_dir.join(target_path))
    }
}

pub(crate) fn is_git_repo_in_process(cwd: &Path) -> bool {
    let Ok(canon) = std::fs::canonicalize(cwd) else {
        return false;
    };
    if !canon.is_dir() {
        return false;
    }
    if canon
        .components()
        .any(|c| matches!(c, std::path::Component::Normal(name) if name == ".git"))
    {
        return false;
    }

    for dir in canon.ancestors() {
        let dot_git = dir.join(".git");
        let Ok(meta) = std::fs::metadata(&dot_git) else {
            continue;
        };
        if meta.is_dir() {
            if dot_git.join("HEAD").is_file() {
                return true;
            }
            continue;
        }
        if meta.is_file() {
            return parse_gitdir_file(&dot_git, dir)
                .is_some_and(|target| is_valid_git_dir(&target));
        }
    }
    false
}

async fn is_git_repo_with_runner(runner: &impl CommandRunner, cwd: &Path) -> bool {
    runner.is_git_repo(cwd).await
}

pub async fn is_git_repo(cwd: &Path) -> bool {
    is_git_repo_with_runner(&TokioCommandRunner, cwd).await
}

pub async fn create_worktree(repo_cwd: &Path, target_dir: &Path) -> RpcResult<String> {
    if let Some(parent) = target_dir.parent() {
        std::fs::create_dir_all(parent).map_err(internal_err)?;
    }
    let t = target_dir.to_string_lossy().to_string();
    let (code, _out, err) = run_git(
        repo_cwd,
        &["worktree", "add", "--detach", &t, "HEAD"],
        60_000,
    )
    .await;
    if code != 0 {
        return Err(RpcError::new(
            "WORKSPACE_ERROR",
            format!("git worktree add failed: {}", err),
        )
        .with_reason("worktree_create_failed"));
    }
    Ok(t)
}

pub async fn remove_worktree(repo_cwd: &Path, target_dir: &Path) {
    let t = target_dir.to_string_lossy().to_string();
    let _ = run_git(repo_cwd, &["worktree", "remove", "--force", &t], 60_000).await;
}

/// Creates a detached worktree at `target_dir` and restores `tree_oid` inside it without
/// mutating `repo_cwd`. Cleans up `target_dir` and its git worktree entry if restoration fails.
pub async fn create_worktree_from_tree(
    repo_cwd: &Path,
    target_dir: &Path,
    home: &Path,
    task_id: &str,
    tree_oid: &str,
) -> RpcResult<String> {
    let wt_path = create_worktree(repo_cwd, target_dir).await?;
    if let Err(err) = restore_checkpoint_snapshot(target_dir, home, task_id, tree_oid).await {
        remove_worktree(repo_cwd, target_dir).await;
        if target_dir.exists() {
            let _ = std::fs::remove_dir_all(target_dir);
        }
        return Err(err);
    }
    Ok(wt_path)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInspection {
    pub exists: bool,
    pub dirty_count: i64,
    pub untracked_count: i64,
    pub staged_count: i64,
    pub unstaged_count: i64,
    pub ahead_of_repo_head: i64,
    pub branch: Option<String>,
    pub detached: bool,
    pub clean: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRemovalResult {
    pub removed: bool,
    pub pruned: bool,
    pub already_missing: bool,
}

/// Resolve the parent repository root for a git worktree by inspecting its `.git`
/// gitdir file or falling back to `git rev-parse --git-common-dir`.
pub async fn resolve_worktree_repo_root(worktree_path: &Path) -> Option<PathBuf> {
    let dot_git = worktree_path.join(".git");
    if dot_git.is_file()
        && let Some(gitdir) = parse_gitdir_file(&dot_git, worktree_path)
    {
        // Typical worktree gitdir: <repo>/.git/worktrees/<name>
        if let Some(worktrees_dir) = gitdir.parent()
            && worktrees_dir.file_name().and_then(|n| n.to_str()) == Some("worktrees")
            && let Some(dot_git_dir) = worktrees_dir.parent()
            && dot_git_dir.file_name().and_then(|n| n.to_str()) == Some(".git")
            && let Some(repo_root) = dot_git_dir.parent()
        {
            return Some(repo_root.to_path_buf());
        }
    }
    if tokio::fs::try_exists(worktree_path).await.unwrap_or(false) {
        let (code, out, _) =
            run_git(worktree_path, &["rev-parse", "--git-common-dir"], 10_000).await;
        if code == 0 {
            let trimmed = out.trim();
            if !trimmed.is_empty() {
                let common = PathBuf::from(trimmed);
                let resolved = if common.is_absolute() {
                    common
                } else {
                    worktree_path.join(common)
                };
                let canon = tokio::fs::canonicalize(&resolved).await.unwrap_or(resolved);
                if canon.file_name().and_then(|n| n.to_str()) == Some(".git")
                    && let Some(parent) = canon.parent()
                {
                    return Some(parent.to_path_buf());
                }
            }
        }
    }
    None
}

/// Inspect a worktree for existence, dirty/untracked files, branch state, and commits ahead
/// of the main repository `HEAD`.
pub async fn inspect_worktree(
    repo_root: Option<&Path>,
    worktree_path: &Path,
) -> WorktreeInspection {
    if !tokio::fs::try_exists(worktree_path).await.unwrap_or(false) {
        return WorktreeInspection {
            exists: false,
            dirty_count: 0,
            untracked_count: 0,
            staged_count: 0,
            unstaged_count: 0,
            ahead_of_repo_head: 0,
            branch: None,
            detached: false,
            clean: true,
        };
    }

    let (status_code, status_out, _) = run_git(
        worktree_path,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
        ],
        15_000,
    )
    .await;

    let parsed = if status_code == 0 {
        parse_porcelain_v2_status(&status_out)
    } else {
        PorcelainV2Status::default()
    };

    let resolved_root = match repo_root {
        Some(r) => Some(r.to_path_buf()),
        None => resolve_worktree_repo_root(worktree_path).await,
    };

    let mut ahead_of_repo_head = 0i64;
    if let Some(root) = resolved_root.as_deref() {
        let (head_code, head_out, _) =
            run_git(root, &["rev-parse", "--verify", "HEAD"], 10_000).await;
        let main_head = head_out.trim();
        if head_code == 0 && !main_head.is_empty() {
            let range = format!("{main_head}..HEAD");
            let (rev_code, rev_out, _) =
                run_git(worktree_path, &["rev-list", "--count", &range], 10_000).await;
            if rev_code == 0
                && let Ok(n) = rev_out.trim().parse::<i64>()
            {
                ahead_of_repo_head = n;
            }
        }
    }

    let clean = parsed.dirty_count == 0 && ahead_of_repo_head == 0;
    WorktreeInspection {
        exists: true,
        dirty_count: parsed.dirty_count,
        untracked_count: parsed.untracked_count,
        staged_count: parsed.staged_count,
        unstaged_count: parsed.unstaged_count,
        ahead_of_repo_head,
        branch: parsed.branch,
        detached: parsed.detached,
        clean,
    }
}

/// Prune stale worktree administrative files in `repo_root`.
pub async fn prune_worktrees(repo_root: &Path) -> RpcResult<()> {
    if !tokio::fs::try_exists(repo_root).await.unwrap_or(false) || !is_git_repo(repo_root).await {
        return Ok(());
    }
    let (code, _out, err) = run_git(repo_root, &["worktree", "prune"], 30_000).await;
    if code != 0 {
        return Err(RpcError::new(
            "WORKSPACE_ERROR",
            format!("git worktree prune failed: {}", err.trim()),
        )
        .with_reason("worktree_prune_failed"));
    }
    Ok(())
}

/// Safely remove a git worktree after checking for uncommitted/untracked files and
/// commits ahead of the main repo `HEAD` (unless `force` is true), then run `git worktree prune`.
pub async fn remove_worktree_safe(
    repo_root: &Path,
    worktree_path: &Path,
    force: bool,
) -> RpcResult<WorktreeRemovalResult> {
    if !tokio::fs::try_exists(worktree_path).await.unwrap_or(false) {
        let _ = prune_worktrees(repo_root).await;
        return Ok(WorktreeRemovalResult {
            removed: false,
            pruned: true,
            already_missing: true,
        });
    }

    if !force {
        let insp = inspect_worktree(Some(repo_root), worktree_path).await;
        if !insp.clean {
            return Err(RpcError::conflict(
                "WORKTREE_DIRTY",
                format!(
                    "worktree has uncommitted or unmerged changes (dirty={}, untracked={}, ahead={})",
                    insp.dirty_count, insp.untracked_count, insp.ahead_of_repo_head
                ),
            )
            .with_reason("worktree_dirty")
            .with_details(json!({
                "worktreePath": worktree_path.to_string_lossy(),
                "repoRoot": repo_root.to_string_lossy(),
                "dirtyCount": insp.dirty_count,
                "untrackedCount": insp.untracked_count,
                "stagedCount": insp.staged_count,
                "unstagedCount": insp.unstaged_count,
                "aheadOfRepoHead": insp.ahead_of_repo_head,
            })));
        }
    }

    let t = worktree_path.to_string_lossy().to_string();
    let args: Vec<&str> = if force {
        vec!["worktree", "remove", "--force", &t]
    } else {
        vec!["worktree", "remove", &t]
    };
    let (code, _out, err) = run_git(repo_root, &args, 60_000).await;
    if code != 0 {
        // If git no longer tracks this directory as a registered worktree, remove it directly
        // now that cleanliness (or force) has already been verified.
        if tokio::fs::try_exists(worktree_path).await.unwrap_or(false) {
            let lower = err.to_ascii_lowercase();
            if lower.contains("not a working tree") || !is_git_repo(repo_root).await {
                tokio::fs::remove_dir_all(worktree_path)
                    .await
                    .map_err(|e| {
                        RpcError::new(
                            "WORKSPACE_ERROR",
                            format!("failed to remove orphan worktree dir: {e}"),
                        )
                        .with_reason("worktree_remove_failed")
                    })?;
            } else {
                return Err(RpcError::new(
                    "WORKSPACE_ERROR",
                    format!("git worktree remove failed: {}", err.trim()),
                )
                .with_reason("worktree_remove_failed"));
            }
        }
    }

    let _ = prune_worktrees(repo_root).await;
    Ok(WorktreeRemovalResult {
        removed: true,
        pruned: true,
        already_missing: false,
    })
}

const MAX_DIFF_FILE_BYTES: usize = 1024 * 1024;
const MAX_DIFF_PATCH_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepoDiffMode {
    #[default]
    Full,
    Summary,
    Patch,
}

impl RepoDiffMode {
    pub fn parse(raw: Option<&str>) -> RpcResult<Self> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("full") => Ok(Self::Full),
            Some("summary") => Ok(Self::Summary),
            Some("patch") => Ok(Self::Patch),
            Some(other) => Err(RpcError::invalid(format!(
                "invalid repo.diff mode '{}': expected 'full', 'summary', or 'patch'",
                other
            ))),
        }
    }
}

struct ParsedStatusEntry {
    path: String,
    old_path: Option<String>,
    status_label: &'static str,
    staged: bool,
    unstaged: bool,
    is_untracked: bool,
}

fn parse_porcelain_z_entries(
    status_out: &str,
    max_entries: usize,
) -> (Vec<ParsedStatusEntry>, bool) {
    let parts: Vec<&str> = status_out.split('\0').collect();
    let status_truncated = parts.len() > 200;
    let mut parsed_entries = Vec::new();
    let mut i = 0usize;
    while i < parts.len() && parsed_entries.len() < max_entries {
        let entry = parts[i];
        i += 1;
        if entry.len() < 4 {
            continue;
        }
        let xy = &entry[..2];
        let path = entry[3..].to_string();
        let mut old_path = None;
        if (xy.starts_with('R') || xy.starts_with('C')) && i < parts.len() {
            old_path = Some(parts[i].to_string());
            i += 1;
        }
        if crate::drivers::has_sensitive_dir_component(Path::new(&path)) {
            continue;
        }
        let xy_bytes = xy.as_bytes();
        let x_ch = xy_bytes.first().copied().unwrap_or(b' ') as char;
        let y_ch = xy_bytes.get(1).copied().unwrap_or(b' ') as char;
        let is_untracked = xy == "??";
        let (staged, unstaged) = if is_untracked {
            (false, true)
        } else {
            (x_ch != ' ' && x_ch != '?', y_ch != ' ')
        };
        let status_label = if is_untracked {
            "added"
        } else if xy.contains('D') {
            "deleted"
        } else if xy.contains('R') {
            "renamed"
        } else if x_ch == 'A' {
            "added"
        } else {
            "modified"
        };
        parsed_entries.push(ParsedStatusEntry {
            path,
            old_path,
            status_label,
            staged,
            unstaged,
            is_untracked,
        });
    }
    (parsed_entries, status_truncated)
}

fn parse_numstat_z(raw: &str) -> std::collections::HashMap<String, (i64, i64)> {
    let mut map = std::collections::HashMap::new();
    let parts: Vec<&str> = raw.split('\0').collect();
    let mut i = 0usize;
    while i < parts.len() {
        let rec = parts[i];
        i += 1;
        if rec.is_empty() {
            continue;
        }
        let mut cols = rec.splitn(3, '\t');
        let (Some(add_s), Some(del_s), Some(path_part)) = (cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        let adds = add_s.parse::<i64>().unwrap_or(0);
        let dels = del_s.parse::<i64>().unwrap_or(0);
        if path_part.is_empty() {
            // Rename/copy format under `-z`: `<adds>\t<dels>\t\0<old_path>\0<new_path>\0`.
            if i + 1 < parts.len() {
                let new_path = parts[i + 1];
                i += 2;
                if !new_path.is_empty() {
                    map.insert(new_path.to_string(), (adds, dels));
                }
            }
        } else {
            map.insert(path_part.to_string(), (adds, dels));
        }
    }
    map
}

async fn git_diff_numstat(
    cwd: &Path,
    tracked_diff_paths: &[String],
) -> std::collections::HashMap<String, (i64, i64)> {
    if tracked_diff_paths.is_empty() {
        return std::collections::HashMap::new();
    }
    let mut args: Vec<&str> = Vec::with_capacity(8 + tracked_diff_paths.len());
    args.extend([
        "diff",
        "--numstat",
        "-z",
        "--no-ext-diff",
        "--no-textconv",
        "-M",
        "HEAD",
        "--",
    ]);
    for p in tracked_diff_paths {
        args.push(p.as_str());
    }
    let (dc, out, _) = run_git(cwd, &args, 30_000).await;
    if dc == 0 {
        return parse_numstat_z(&out);
    }
    // Unborn HEAD (empty repo with staged files): fall back to --cached.
    let mut cached_args: Vec<&str> = Vec::with_capacity(8 + tracked_diff_paths.len());
    cached_args.extend([
        "diff",
        "--numstat",
        "-z",
        "--no-ext-diff",
        "--no-textconv",
        "-M",
        "--cached",
        "--",
    ]);
    for p in tracked_diff_paths {
        cached_args.push(p.as_str());
    }
    let (cc, cached_out, _) = run_git(cwd, &cached_args, 30_000).await;
    if cc == 0 {
        parse_numstat_z(&cached_out)
    } else {
        std::collections::HashMap::new()
    }
}

fn read_working_tree_file_sync(cwd: &Path, canon_cwd: &Path, rel_path: &str) -> String {
    let full = cwd.join(rel_path);
    if let Ok(canon_full) = std::fs::canonicalize(&full)
        && canon_full.starts_with(canon_cwd)
        && !crate::drivers::has_sensitive_dir_component(&canon_full)
        && std::fs::metadata(&canon_full)
            .map(|m| m.is_file())
            .unwrap_or(false)
    {
        read_capped_sync(&canon_full, MAX_DIFF_FILE_BYTES)
    } else {
        String::new()
    }
}

fn count_lines_capped_sync(cwd: &Path, canon_cwd: &Path, rel_path: &str, max_bytes: usize) -> i64 {
    use std::io::Read;
    let full = cwd.join(rel_path);
    let Ok(canon_full) = std::fs::canonicalize(&full) else {
        return 0;
    };
    if !canon_full.starts_with(canon_cwd)
        || crate::drivers::has_sensitive_dir_component(&canon_full)
        || !std::fs::metadata(&canon_full)
            .map(|m| m.is_file())
            .unwrap_or(false)
    {
        return 0;
    }
    let Ok(file) = std::fs::File::open(&canon_full) else {
        return 0;
    };
    let mut reader = file.take(max_bytes as u64);
    let mut buf = [0u8; 8192];
    let mut lines = 0i64;
    let mut total = 0usize;
    let mut last_byte = b'\n';
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                total += n;
                last_byte = buf[n - 1];
                lines += buf[..n].iter().filter(|&&b| b == b'\n').count() as i64;
            }
        }
    }
    if total > 0 && last_byte != b'\n' {
        lines += 1;
    }
    lines
}

async fn batch_git_cat_file(
    cwd: &Path,
    specs: &[String],
    max_bytes_per_file: usize,
    timeout_ms: u64,
) -> Vec<String> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    if specs.is_empty() {
        return Vec::new();
    }
    let mut cmd = build_tokio_git_command(
        cwd,
        &["cat-file", "--batch"],
        &[],
        GitCommandProfile::read_only(),
    );
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let Ok(mut child) = cmd.spawn() else {
        return vec![String::new(); specs.len()];
    };
    let Some(mut stdin) = child.stdin.take() else {
        return vec![String::new(); specs.len()];
    };
    let Some(stdout) = child.stdout.take() else {
        return vec![String::new(); specs.len()];
    };

    let mut input = Vec::with_capacity(specs.iter().map(|s| s.len() + 1).sum());
    for spec in specs {
        input.extend_from_slice(spec.as_bytes());
        input.push(b'\n');
    }
    let expected = specs.len();

    let fut = async move {
        let write_fut = async move {
            let _ = stdin.write_all(&input).await;
            let _ = stdin.shutdown().await;
            drop(stdin);
        };
        let read_fut = async move {
            let mut reader = BufReader::new(stdout);
            let mut out = Vec::with_capacity(expected);
            let mut header = String::new();
            let keep_cap = max_bytes_per_file.saturating_add(4);
            let mut discard_buf = [0u8; 8192];

            for _ in 0..expected {
                header.clear();
                match reader.read_line(&mut header).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let trimmed = header.trim_end_matches(['\r', '\n']);
                let mut parts = trimmed.split(' ');
                let parsed = match (parts.next(), parts.next(), parts.next(), parts.next()) {
                    (Some(_oid), Some(obj_type), Some(size_str), None)
                        if matches!(obj_type, "blob" | "tree" | "commit" | "tag") =>
                    {
                        size_str.parse::<usize>().ok().map(|sz| (obj_type, sz))
                    }
                    _ => None,
                };
                let Some((obj_type, size)) = parsed else {
                    out.push(String::new());
                    continue;
                };
                let keep_len = size.min(keep_cap);
                let mut buf = vec![0u8; keep_len];
                if keep_len > 0 && reader.read_exact(&mut buf).await.is_err() {
                    break;
                }
                let mut remaining = size - keep_len;
                let mut failed = false;
                while remaining > 0 {
                    let chunk = remaining.min(discard_buf.len());
                    if reader.read_exact(&mut discard_buf[..chunk]).await.is_err() {
                        failed = true;
                        break;
                    }
                    remaining -= chunk;
                }
                if failed {
                    break;
                }
                // Consume the trailing '\n' emitted by `git cat-file --batch`.
                let mut nl = [0u8; 1];
                let _ = reader.read_exact(&mut nl).await;
                if obj_type == "blob" {
                    out.push(truncate_bytes(
                        &String::from_utf8_lossy(&buf),
                        max_bytes_per_file,
                    ));
                } else {
                    out.push(String::new());
                }
            }
            out
        };

        let (_, mut results) = tokio::join!(write_fut, read_fut);
        let _ = child.wait().await;
        results.resize(expected, String::new());
        results
    };

    tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), fut)
        .await
        .unwrap_or_else(|_| vec![String::new(); expected])
}

pub async fn repo_diff(cwd: &Path) -> RpcResult<(Vec<DiffFileEntry>, String, Value)> {
    repo_diff_with_options(cwd, RepoDiffMode::Full, None).await
}

pub async fn repo_diff_with_options(
    cwd: &Path,
    mode: RepoDiffMode,
    selected_path: Option<&str>,
) -> RpcResult<(Vec<DiffFileEntry>, String, Value)> {
    if !is_git_repo(cwd).await {
        return Ok((
            Vec::new(),
            String::new(),
            json!({ "cwd": cwd, "isGitRepo": false, "files": 0 }),
        ));
    }
    let (code, status_out, _) = run_git(
        cwd,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        20_000,
    )
    .await;
    if code != 0 {
        return Err(RpcError::new("WORKSPACE_ERROR", "git status failed"));
    }

    let (parsed_entries, status_truncated) = parse_porcelain_z_entries(&status_out, 100);

    let want_patch = !matches!(mode, RepoDiffMode::Summary);
    let mut old_content_indices: Vec<usize> = Vec::new();
    let mut old_content_specs: Vec<String> = Vec::new();
    let mut tracked_diff_paths: Vec<String> = Vec::new();
    let mut read_plan: Vec<(usize, String, bool, bool)> = Vec::new();

    for (idx, entry) in parsed_entries.iter().enumerate() {
        let is_selected = selected_path.is_some_and(|sp| sp == entry.path);
        if !entry.is_untracked {
            tracked_diff_paths.push(entry.path.clone());
            if let Some(op) = &entry.old_path
                && op != &entry.path
            {
                tracked_diff_paths.push(op.clone());
            }
            let want_old = match mode {
                RepoDiffMode::Full => true,
                RepoDiffMode::Summary => is_selected,
                RepoDiffMode::Patch => false,
            };
            if want_old {
                old_content_indices.push(idx);
                let old_p = entry.old_path.as_deref().unwrap_or(&entry.path);
                old_content_specs.push(format!("HEAD:{}", old_p));
            }
        }
        let want_new_content = match mode {
            RepoDiffMode::Full => true,
            RepoDiffMode::Summary => is_selected,
            RepoDiffMode::Patch => entry.is_untracked,
        };
        let want_untracked_line_count = entry.is_untracked && !want_new_content;
        if want_new_content || want_untracked_line_count {
            read_plan.push((
                idx,
                entry.path.clone(),
                want_new_content,
                want_untracked_line_count,
            ));
        }
    }

    let cwd_for_reads = cwd.to_path_buf();
    let entry_count = parsed_entries.len();
    let read_new_contents_fut = tokio::task::spawn_blocking(move || {
        let canon_cwd =
            std::fs::canonicalize(&cwd_for_reads).unwrap_or_else(|_| cwd_for_reads.clone());
        let mut contents = vec![String::new(); entry_count];
        let mut untracked_line_counts = vec![0i64; entry_count];
        for (idx, rel_path, want_new_content, want_line_count) in read_plan {
            if want_new_content {
                let content = read_working_tree_file_sync(&cwd_for_reads, &canon_cwd, &rel_path);
                untracked_line_counts[idx] = content.lines().count() as i64;
                contents[idx] = content;
            } else if want_line_count {
                untracked_line_counts[idx] = count_lines_capped_sync(
                    &cwd_for_reads,
                    &canon_cwd,
                    &rel_path,
                    MAX_DIFF_FILE_BYTES,
                );
            }
        }
        (contents, untracked_line_counts)
    });

    let cat_file_fut = batch_git_cat_file(cwd, &old_content_specs, MAX_DIFF_FILE_BYTES, 30_000);
    let numstat_fut = git_diff_numstat(cwd, &tracked_diff_paths);

    let diff_fut = async {
        if !want_patch || tracked_diff_paths.is_empty() {
            return (0i64, String::new());
        }
        let mut args: Vec<&str> = Vec::with_capacity(6 + tracked_diff_paths.len());
        args.extend(["diff", "--no-ext-diff", "--no-textconv", "-M", "HEAD", "--"]);
        for p in &tracked_diff_paths {
            args.push(p.as_str());
        }
        let (dc, patch_txt, _) = run_git(cwd, &args, 30_000).await;
        if dc == 0 {
            (dc, patch_txt)
        } else {
            // Unborn HEAD (empty repo with staged files): fall back to a single --cached diff.
            let mut cached_args: Vec<&str> = Vec::with_capacity(5 + tracked_diff_paths.len());
            cached_args.extend(["diff", "--no-ext-diff", "--no-textconv", "--cached", "--"]);
            for p in &tracked_diff_paths {
                cached_args.push(p.as_str());
            }
            let (cc, cached_txt, _) = run_git(cwd, &cached_args, 30_000).await;
            (cc, cached_txt)
        }
    };

    let (new_contents_res, tracked_old_contents, numstat_map, (_diff_code, tracked_patch)) =
        tokio::join!(read_new_contents_fut, cat_file_fut, numstat_fut, diff_fut);
    let (new_contents, untracked_line_counts) = new_contents_res.map_err(RpcError::internal)?;

    let cwd_for_summary = cwd.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut old_contents = vec![String::new(); parsed_entries.len()];
        for (entry_idx, val) in old_content_indices.into_iter().zip(tracked_old_contents) {
            old_contents[entry_idx] = val;
        }

        let mut patches = String::new();
        if want_patch && !tracked_patch.is_empty() {
            patches.push_str(&tracked_patch);
            if !tracked_patch.ends_with('\n') {
                patches.push('\n');
            }
        }

        let mut files = Vec::with_capacity(parsed_entries.len());
        for (((entry, new_content), old_content), untracked_lines) in parsed_entries
            .into_iter()
            .zip(new_contents)
            .zip(old_contents)
            .zip(untracked_line_counts)
        {
            let (adds, dels) = if entry.is_untracked {
                (untracked_lines, 0)
            } else {
                numstat_map.get(&entry.path).copied().unwrap_or((0, 0))
            };
            if want_patch
                && (entry.is_untracked
                    || (tracked_patch.is_empty()
                        && entry.status_label == "added"
                        && !new_content.is_empty()))
            {
                patches.push_str(&format_untracked_patch(&entry.path, &new_content));
            }
            let (entry_old, entry_new) = if matches!(mode, RepoDiffMode::Patch) {
                (String::new(), String::new())
            } else {
                (old_content, new_content)
            };
            files.push(DiffFileEntry {
                path: entry.path,
                old_path: entry.old_path,
                status: entry.status_label.to_string(),
                old_content: entry_old,
                new_content: entry_new,
                additions: adds,
                deletions: dels,
                staged: entry.staged,
                unstaged: entry.unstaged,
            });
        }

        let summary = json!({
            "cwd": cwd_for_summary,
            "isGitRepo": true,
            "files": files.len(),
            "additions": files.iter().map(|f| f.additions).sum::<i64>(),
            "deletions": files.iter().map(|f| f.deletions).sum::<i64>(),
            "truncated": patches.len() > MAX_DIFF_PATCH_BYTES || status_truncated,
        });
        (
            files,
            if want_patch {
                truncate_bytes(&patches, MAX_DIFF_PATCH_BYTES)
            } else {
                String::new()
            },
            summary,
        )
    })
    .await
    .map_err(RpcError::internal)
}

pub async fn repo_diff_file(cwd: &Path, rel_path: &str) -> RpcResult<DiffFileEntry> {
    if !is_git_repo(cwd).await {
        return Err(RpcError::new("WORKSPACE_ERROR", "not a git repository"));
    }
    let norm = validate_repo_rel_path(cwd, rel_path)?;
    if crate::drivers::has_sensitive_dir_component(Path::new(&norm)) {
        return Err(RpcError::forbidden("sensitive path rejected").with_reason("sensitive_path"));
    }

    let (code, status_out, _) = run_git(
        cwd,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--",
            &norm,
        ],
        15_000,
    )
    .await;
    if code != 0 {
        return Err(RpcError::new("WORKSPACE_ERROR", "git status failed"));
    }

    let (entries, _) = parse_porcelain_z_entries(&status_out, 8);
    let parsed = entries.into_iter().find(|e| e.path == norm);
    let (old_path, status_label, staged, unstaged, is_untracked) = match parsed {
        Some(e) => (
            e.old_path,
            e.status_label,
            e.staged,
            e.unstaged,
            e.is_untracked,
        ),
        None => (None, "modified", false, false, false),
    };

    let cwd_owned = cwd.to_path_buf();
    let norm_for_read = norm.clone();
    let read_new_fut = tokio::task::spawn_blocking(move || {
        let canon_cwd = std::fs::canonicalize(&cwd_owned).unwrap_or_else(|_| cwd_owned.clone());
        read_working_tree_file_sync(&cwd_owned, &canon_cwd, &norm_for_read)
    });

    let old_specs = if is_untracked {
        Vec::new()
    } else {
        let old_p = old_path.as_deref().unwrap_or(&norm);
        vec![format!("HEAD:{}", old_p)]
    };
    let cat_file_fut = batch_git_cat_file(cwd, &old_specs, MAX_DIFF_FILE_BYTES, 15_000);

    let mut numstat_paths = Vec::new();
    if !is_untracked {
        numstat_paths.push(norm.clone());
        if let Some(op) = &old_path
            && op != &norm
        {
            numstat_paths.push(op.clone());
        }
    }
    let numstat_fut = git_diff_numstat(cwd, &numstat_paths);

    let (new_res, old_vec, numstat_map) = tokio::join!(read_new_fut, cat_file_fut, numstat_fut);
    let new_content = new_res.map_err(RpcError::internal)?;
    let old_content = old_vec.into_iter().next().unwrap_or_default();
    let (additions, deletions) = if is_untracked {
        (new_content.lines().count() as i64, 0)
    } else {
        numstat_map.get(&norm).copied().unwrap_or((0, 0))
    };

    Ok(DiffFileEntry {
        path: norm,
        old_path,
        status: status_label.to_string(),
        old_content,
        new_content,
        additions,
        deletions,
        staged,
        unstaged,
    })
}

fn format_untracked_patch(path: &str, new_content: &str) -> String {
    if new_content.contains('\0') {
        return format!(
            "diff --git a/{path} b/{path}\nnew file mode 100644\nBinary files /dev/null and b/{path} differ\n"
        );
    }
    let lines: Vec<&str> = new_content.lines().take(2000).collect();
    if lines.is_empty() {
        return format!("diff --git a/{path} b/{path}\nnew file mode 100644\n");
    }
    let mut hunk = String::new();
    for l in &lines {
        hunk.push('+');
        hunk.push_str(l);
        hunk.push('\n');
    }
    format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n{hunk}",
        lines.len()
    )
}

pub fn validate_repo_rel_path(cwd: &Path, rel_path: &str) -> RpcResult<String> {
    let raw = rel_path.trim();
    if raw.is_empty() || raw.contains('\0') {
        return Err(RpcError::invalid("path required"));
    }
    let norm_slashes = raw.replace('\\', "/");
    if norm_slashes.starts_with('/') || Path::new(raw).is_absolute() {
        return Err(RpcError::forbidden("不允许使用绝对路径").with_reason("path_traversal"));
    }
    let mut clean_parts: Vec<&str> = Vec::new();
    for seg in norm_slashes.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg == ".git" {
            return Err(
                RpcError::forbidden("不允许路径穿越或访问 .git 目录").with_reason("path_traversal")
            );
        }
        clean_parts.push(seg);
    }
    if clean_parts.is_empty() {
        return Err(RpcError::invalid("path required"));
    }
    let norm = clean_parts.join("/");
    let root = std::fs::canonicalize(cwd)
        .map_err(|e| RpcError::not_found(format!("工程目录不存在: {}", e)))?;
    let target = root.join(&norm);
    // Verify nearest existing ancestor stays inside repo root to prevent symlink escape.
    let mut cur = target.parent().unwrap_or(&root);
    while !cur.exists() {
        match cur.parent() {
            Some(p) => cur = p,
            None => break,
        }
    }
    let canon_ancestor = std::fs::canonicalize(cur)
        .map_err(|_| RpcError::forbidden("路径越界不允许").with_reason("path_traversal"))?;
    if !canon_ancestor.starts_with(&root) {
        return Err(RpcError::forbidden("路径越界不允许").with_reason("path_traversal"));
    }
    Ok(norm)
}

pub fn is_protected_path(norm_rel: &str, protected_paths: &[String]) -> bool {
    let target = norm_rel.trim().trim_start_matches("./").replace('\\', "/");
    protected_paths.iter().any(|p| {
        let r = p
            .trim()
            .trim_start_matches("./")
            .trim_end_matches('/')
            .replace('\\', "/");
        if r.is_empty() {
            return false;
        }
        target == r
            || target.starts_with(&format!("{}/", r))
            || target.ends_with(&format!("/{}", r))
    })
}

pub async fn repo_stage(cwd: &Path, rel_path: &str) -> RpcResult<Value> {
    if !is_git_repo(cwd).await {
        return Err(RpcError::new("WORKSPACE_ERROR", "not a git repository"));
    }
    let norm = validate_repo_rel_path(cwd, rel_path)?;
    let (code, _out, err) = run_git(cwd, &["add", "--", &norm], 15_000).await;
    if code != 0 {
        return Err(RpcError::new(
            "WORKSPACE_ERROR",
            format!("git add failed: {}", err.trim()),
        ));
    }
    Ok(json!({ "ok": true, "path": norm, "action": "stage" }))
}

pub async fn repo_unstage(cwd: &Path, rel_path: &str) -> RpcResult<Value> {
    if !is_git_repo(cwd).await {
        return Err(RpcError::new("WORKSPACE_ERROR", "not a git repository"));
    }
    let norm = validate_repo_rel_path(cwd, rel_path)?;
    let (has_head, _, _) = run_git(cwd, &["rev-parse", "--verify", "HEAD"], 5_000).await;
    let (code, _out, err) = if has_head == 0 {
        run_git(cwd, &["reset", "HEAD", "--", &norm], 15_000).await
    } else {
        run_git(cwd, &["rm", "--cached", "--", &norm], 15_000).await
    };
    if code != 0 {
        return Err(RpcError::new(
            "WORKSPACE_ERROR",
            format!("git unstage failed: {}", err.trim()),
        ));
    }
    Ok(json!({ "ok": true, "path": norm, "action": "unstage" }))
}

pub async fn repo_discard(
    cwd: &Path,
    rel_path: &str,
    protected_paths: &[String],
) -> RpcResult<Value> {
    if !is_git_repo(cwd).await {
        return Err(RpcError::new("WORKSPACE_ERROR", "not a git repository"));
    }
    let norm = validate_repo_rel_path(cwd, rel_path)?;
    if is_protected_path(&norm, protected_paths) {
        return Err(
            RpcError::forbidden(format!("受保护路径不允许丢弃: {}", norm))
                .with_reason("protected_path"),
        );
    }
    let (in_head, _, _) = run_git(cwd, &["cat-file", "-e", &format!("HEAD:{}", norm)], 5_000).await;
    if in_head == 0 {
        let _ = run_git(cwd, &["reset", "HEAD", "--", &norm], 15_000).await;
        let (code, _out, err) = run_git(cwd, &["checkout", "HEAD", "--", &norm], 15_000).await;
        if code != 0 {
            return Err(RpcError::new(
                "WORKSPACE_ERROR",
                format!("git checkout HEAD failed: {}", err.trim()),
            ));
        }
        Ok(json!({ "ok": true, "path": norm, "action": "discard", "mode": "restored_head" }))
    } else {
        let _ = run_git(
            cwd,
            &["rm", "--cached", "-f", "--ignore-unmatch", "--", &norm],
            15_000,
        )
        .await;
        let full = cwd.join(&norm);
        if full.symlink_metadata().is_ok() {
            if full.is_dir()
                && !full
                    .symlink_metadata()
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false)
            {
                return Err(RpcError::forbidden("不允许直接删除目录"));
            }
            std::fs::remove_file(&full).map_err(|e| {
                RpcError::new(
                    "WORKSPACE_ERROR",
                    format!("delete untracked file failed: {}", e),
                )
            })?;
        }
        Ok(json!({ "ok": true, "path": norm, "action": "discard", "mode": "deleted_untracked" }))
    }
}

async fn run_git_with_stdin(
    cwd: &Path,
    args: &[&str],
    stdin_data: &[u8],
    timeout_ms: u64,
) -> (i64, String, String) {
    use tokio::io::AsyncWriteExt;
    #[cfg(test)]
    let _ = TEST_GIT_SPAWN_COUNT.try_with(|c| {
        c.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    });
    let mut cmd = build_tokio_git_command(cwd, args, &[], GitCommandProfile::read_only());
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (127, String::new(), e.to_string()),
    };
    let mut stdin = child.stdin.take();
    let payload = stdin_data.to_vec();
    let fut = async move {
        if let Some(mut s) = stdin.take() {
            let _ = s.write_all(&payload).await;
            let _ = s.shutdown().await;
            drop(s);
        }
        child.wait_with_output().await
    };
    match tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), fut).await {
        Ok(Ok(out)) => (
            out.status.code().unwrap_or(-1) as i64,
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ),
        Ok(Err(e)) => (127, String::new(), e.to_string()),
        Err(_) => (-9, String::new(), "git command timed out".into()),
    }
}

fn parse_hunk_header_counts(line: &str) -> Option<(usize, usize)> {
    let rest = line.strip_prefix("@@ ")?;
    let end_idx = rest.find(" @@")?;
    let range_spec = &rest[..end_idx];
    let mut parts = range_spec.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let parse_count = |spec: &str| -> Option<usize> {
        if let Some((start_s, count_s)) = spec.split_once(',') {
            let _ = start_s.parse::<usize>().ok()?;
            count_s.parse::<usize>().ok()
        } else {
            let _ = spec.parse::<usize>().ok()?;
            Some(1)
        }
    };
    Some((parse_count(old_part)?, parse_count(new_part)?))
}

fn normalize_patch_header_path(
    raw: &str,
    expected_prefix: Option<&str>,
) -> RpcResult<Option<String>> {
    let trimmed = raw.split('\t').next().unwrap_or(raw).trim();
    if trimmed == "/dev/null" {
        return Ok(None);
    }
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed);
    if unquoted.is_empty() || unquoted.contains('\0') {
        return Err(RpcError::invalid("invalid patch file path header"));
    }
    let without_prefix = match expected_prefix {
        Some(prefix) => unquoted.strip_prefix(prefix).unwrap_or(unquoted),
        None => unquoted,
    };
    let norm_slashes = without_prefix.replace('\\', "/");
    if norm_slashes.starts_with('/') || Path::new(without_prefix).is_absolute() {
        return Err(RpcError::forbidden("patch header contains absolute path")
            .with_reason("path_traversal"));
    }
    let mut clean_parts: Vec<&str> = Vec::new();
    for seg in norm_slashes.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg == ".git" {
            return Err(
                RpcError::forbidden("patch header contains path traversal or .git")
                    .with_reason("path_traversal"),
            );
        }
        clean_parts.push(seg);
    }
    if clean_parts.is_empty() {
        return Err(RpcError::invalid("invalid patch file path header"));
    }
    Ok(Some(clean_parts.join("/")))
}

fn parse_diff_git_paths(rest: &str) -> RpcResult<(String, String)> {
    let trimmed = rest.trim();
    if let Some((a_part, b_part)) = trimmed.split_once(" b/") {
        let a_norm = normalize_patch_header_path(a_part, Some("a/"))?
            .ok_or_else(|| RpcError::invalid("invalid diff --git header"))?;
        let b_norm = normalize_patch_header_path(&format!("b/{b_part}"), Some("b/"))?
            .ok_or_else(|| RpcError::invalid("invalid diff --git header"))?;
        return Ok((a_norm, b_norm));
    }
    let mut tokens = trimmed.split_whitespace();
    let a_raw = tokens
        .next()
        .ok_or_else(|| RpcError::invalid("invalid diff --git header"))?;
    let b_raw = tokens
        .next()
        .ok_or_else(|| RpcError::invalid("invalid diff --git header"))?;
    if tokens.next().is_some() {
        return Err(RpcError::invalid("invalid diff --git header"));
    }
    let a_norm = normalize_patch_header_path(a_raw, Some("a/"))?
        .ok_or_else(|| RpcError::invalid("invalid diff --git header"))?;
    let b_norm = normalize_patch_header_path(b_raw, Some("b/"))?
        .ok_or_else(|| RpcError::invalid("invalid diff --git header"))?;
    Ok((a_norm, b_norm))
}

pub fn validate_single_file_hunk_patch(norm_rel: &str, patch: &str) -> RpcResult<String> {
    if patch.trim().is_empty() {
        return Err(RpcError::invalid("patch required"));
    }
    if patch.contains('\0') {
        return Err(RpcError::invalid("binary patches are not supported"));
    }
    if patch.len() > MAX_DIFF_PATCH_BYTES {
        return Err(RpcError::invalid("patch exceeds maximum allowed size"));
    }

    let mut diff_git_headers = 0usize;
    let mut minus_headers = 0usize;
    let mut plus_headers = 0usize;
    let mut hunk_count = 0usize;
    let mut matched_target = false;
    let mut old_rem = 0usize;
    let mut new_rem = 0usize;

    let mut raw_lines: Vec<&str> = patch.split('\n').collect();
    if patch.ends_with('\n') {
        raw_lines.pop();
    }

    for raw in raw_lines {
        if old_rem > 0 || new_rem > 0 {
            if let Some(first) = raw.as_bytes().first().copied() {
                match first {
                    b' ' => {
                        old_rem = old_rem.saturating_sub(1);
                        new_rem = new_rem.saturating_sub(1);
                    }
                    b'-' => {
                        old_rem = old_rem.saturating_sub(1);
                    }
                    b'+' => {
                        new_rem = new_rem.saturating_sub(1);
                    }
                    b'\\' => {}
                    _ => {
                        return Err(RpcError::invalid("malformed unified diff hunk line"));
                    }
                }
            } else {
                // Empty line in unified diff body represents an empty context line.
                old_rem = old_rem.saturating_sub(1);
                new_rem = new_rem.saturating_sub(1);
            }
            continue;
        }

        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.starts_with("GIT binary patch") || line.starts_with("Binary files ") {
            return Err(RpcError::invalid(
                "binary patches are not supported for hunk operations",
            ));
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            diff_git_headers += 1;
            if diff_git_headers > 1 {
                return Err(RpcError::invalid(
                    "multi-file patches are not allowed for hunk operations",
                ));
            }
            let (a_norm, b_norm) = parse_diff_git_paths(rest)?;
            if a_norm != norm_rel || b_norm != norm_rel {
                return Err(RpcError::invalid(format!(
                    "patch target '{}' / '{}' does not match path '{}'",
                    a_norm, b_norm, norm_rel
                )));
            }
            matched_target = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            minus_headers += 1;
            if minus_headers > 1 {
                return Err(RpcError::invalid(
                    "multi-file patches are not allowed for hunk operations",
                ));
            }
            if let Some(p) = normalize_patch_header_path(rest, Some("a/"))? {
                if p != norm_rel {
                    return Err(RpcError::invalid(format!(
                        "patch header '{}' does not match path '{}'",
                        p, norm_rel
                    )));
                }
                matched_target = true;
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            plus_headers += 1;
            if plus_headers > 1 {
                return Err(RpcError::invalid(
                    "multi-file patches are not allowed for hunk operations",
                ));
            }
            if let Some(p) = normalize_patch_header_path(rest, Some("b/"))? {
                if p != norm_rel {
                    return Err(RpcError::invalid(format!(
                        "patch header '{}' does not match path '{}'",
                        p, norm_rel
                    )));
                }
                matched_target = true;
            }
            continue;
        }
        if let Some(rest) = line
            .strip_prefix("rename from ")
            .or_else(|| line.strip_prefix("rename to "))
            .or_else(|| line.strip_prefix("copy from "))
            .or_else(|| line.strip_prefix("copy to "))
        {
            if let Some(p) = normalize_patch_header_path(rest, None)?
                && p != norm_rel
            {
                return Err(RpcError::invalid(format!(
                    "patch rename/copy target '{}' does not match path '{}'",
                    p, norm_rel
                )));
            }
            continue;
        }
        if line.starts_with("@@ ") {
            let (old_c, new_c) = parse_hunk_header_counts(line)
                .ok_or_else(|| RpcError::invalid("invalid unified diff hunk header"))?;
            hunk_count += 1;
            old_rem = old_c;
            new_rem = new_c;
            continue;
        }
    }

    if minus_headers != 1 || plus_headers != 1 || !matched_target {
        return Err(RpcError::invalid(
            "patch must target exactly one file matching path",
        ));
    }
    if hunk_count == 0 {
        return Err(RpcError::invalid("patch must contain at least one hunk"));
    }
    if old_rem != 0 || new_rem != 0 {
        return Err(RpcError::invalid("truncated unified diff hunk"));
    }

    let mut normalized = patch.to_string();
    if !normalized.ends_with('\n') {
        normalized.push('\n');
    }
    Ok(normalized)
}

async fn apply_hunk_patch(
    cwd: &Path,
    norm: &str,
    patch: &str,
    check_args: &[&str],
    apply_args: &[&str],
    action: &str,
) -> RpcResult<Value> {
    let normalized_patch = validate_single_file_hunk_patch(norm, patch)?;
    let (check_code, _out, check_err) =
        run_git_with_stdin(cwd, check_args, normalized_patch.as_bytes(), 15_000).await;
    if check_code != 0 {
        return Err(RpcError::new(
            "WORKSPACE_ERROR",
            format!(
                "stale or inapplicable hunk patch (git apply --check failed): {}",
                check_err.trim()
            ),
        ));
    }
    let (apply_code, _out, apply_err) =
        run_git_with_stdin(cwd, apply_args, normalized_patch.as_bytes(), 15_000).await;
    if apply_code != 0 {
        return Err(RpcError::new(
            "WORKSPACE_ERROR",
            format!("git apply failed: {}", apply_err.trim()),
        ));
    }
    Ok(json!({ "ok": true, "path": norm, "action": action }))
}

pub async fn repo_stage_hunk(cwd: &Path, rel_path: &str, patch: &str) -> RpcResult<Value> {
    if !is_git_repo(cwd).await {
        return Err(RpcError::new("WORKSPACE_ERROR", "not a git repository"));
    }
    let norm = validate_repo_rel_path(cwd, rel_path)?;
    apply_hunk_patch(
        cwd,
        &norm,
        patch,
        &["apply", "--check", "--cached", "--unidiff-zero"],
        &["apply", "--cached", "--unidiff-zero"],
        "stageHunk",
    )
    .await
}

pub async fn repo_unstage_hunk(cwd: &Path, rel_path: &str, patch: &str) -> RpcResult<Value> {
    if !is_git_repo(cwd).await {
        return Err(RpcError::new("WORKSPACE_ERROR", "not a git repository"));
    }
    let norm = validate_repo_rel_path(cwd, rel_path)?;
    apply_hunk_patch(
        cwd,
        &norm,
        patch,
        &["apply", "--check", "--cached", "-R", "--unidiff-zero"],
        &["apply", "--cached", "-R", "--unidiff-zero"],
        "unstageHunk",
    )
    .await
}

pub async fn repo_discard_hunk(
    cwd: &Path,
    rel_path: &str,
    patch: &str,
    protected_paths: &[String],
) -> RpcResult<Value> {
    if !is_git_repo(cwd).await {
        return Err(RpcError::new("WORKSPACE_ERROR", "not a git repository"));
    }
    let norm = validate_repo_rel_path(cwd, rel_path)?;
    if is_protected_path(&norm, protected_paths) {
        return Err(
            RpcError::forbidden(format!("受保护路径不允许丢弃: {}", norm))
                .with_reason("protected_path"),
        );
    }
    apply_hunk_patch(
        cwd,
        &norm,
        patch,
        &["apply", "--check", "-R", "--unidiff-zero"],
        &["apply", "-R", "--unidiff-zero"],
        "discardHunk",
    )
    .await
}

fn read_capped_sync(path: &Path, max: usize) -> String {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(path) else {
        return String::new();
    };
    let mut buf = Vec::new();
    if file
        .take((max.saturating_add(4)) as u64)
        .read_to_end(&mut buf)
        .is_err()
    {
        return String::new();
    }
    truncate_bytes(&String::from_utf8_lossy(&buf), max)
}

fn truncate_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) && end > 0 {
        end -= 1;
    }
    s[..end].to_string()
}

pub async fn repo_tree(
    root: &Path,
    subdir: &str,
    limit: i64,
    server_home: &Path,
) -> RpcResult<Value> {
    let root_owned = root.to_path_buf();
    let subdir_owned = subdir.to_string();
    let server_home_owned = server_home.to_path_buf();
    tokio::task::spawn_blocking(move || {
        repo_tree_blocking(&root_owned, &subdir_owned, limit, &server_home_owned)
    })
    .await
    .map_err(RpcError::internal)?
}

fn repo_tree_blocking(
    root: &Path,
    subdir: &str,
    limit: i64,
    server_home: &Path,
) -> RpcResult<Value> {
    let root = std::fs::canonicalize(root)
        .map_err(|e| RpcError::not_found(format!("工程目录不存在: {}", e)))?;
    if crate::workspace::is_inside_server_home(&root, server_home) {
        return Err(RpcError::forbidden("不允许访问服务端数据目录"));
    }
    if crate::drivers::has_sensitive_dir_component(&root) {
        return Err(RpcError::forbidden("不允许访问敏感或 .git 目录"));
    }
    let raw_sub = subdir.trim();
    if !raw_sub.is_empty() {
        let sub_path = Path::new(raw_sub);
        if sub_path.is_absolute()
            || sub_path.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
            || crate::drivers::has_sensitive_dir_component(sub_path)
        {
            return Err(RpcError::forbidden("路径越界不允许"));
        }
    }
    let rel = raw_sub.trim_matches('/');
    let target = if rel.is_empty() {
        root.clone()
    } else {
        root.join(rel)
    };
    let canon = std::fs::canonicalize(&target)
        .map_err(|e| RpcError::not_found(format!("目录不存在: {}", e)))?;
    if !canon.starts_with(&root) {
        return Err(RpcError::forbidden("目录越界"));
    }
    if crate::workspace::is_inside_server_home(&canon, server_home) {
        return Err(RpcError::forbidden("不允许访问服务端数据目录"));
    }
    if crate::drivers::has_sensitive_dir_component(&canon) {
        return Err(RpcError::forbidden("不允许访问敏感或 .git 目录"));
    }
    let lim = limit.clamp(1, 500) as usize;
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let rd = std::fs::read_dir(&canon).map_err(RpcError::internal)?;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if matches!(
            name.as_str(),
            ".git"
                | ".ssh"
                | ".gnupg"
                | ".aws"
                | ".kube"
                | ".docker"
                | "node_modules"
                | "target"
                | "DerivedData"
                | ".gradle"
                | "Pods"
                | ".build"
        ) {
            continue;
        }
        let ft = match e.file_type() {
            Ok(f) => f,
            Err(_) => continue,
        };
        let p = e.path();
        if crate::workspace::is_inside_server_home(&p, server_home) {
            continue;
        }
        let rel_p = p
            .strip_prefix(&root)
            .unwrap_or(&p)
            .to_string_lossy()
            .replace('\\', "/");
        if ft.is_dir() {
            dirs.push(json!({ "name": name, "path": rel_p, "isDir": true, "size": 0 }));
        } else if ft.is_file() {
            let sz = e.metadata().map(|m| m.len()).unwrap_or(0);
            files.push(json!({ "name": name, "path": rel_p, "isDir": false, "size": sz }));
        }
    }
    dirs.sort_by_key(|d| d["name"].as_str().unwrap_or("").to_lowercase());
    files.sort_by_key(|d| d["name"].as_str().unwrap_or("").to_lowercase());
    dirs.extend(files);
    dirs.truncate(lim);
    let parent: Value = if rel.is_empty() {
        Value::Null
    } else {
        let pdir = std::path::Path::new(rel)
            .parent()
            .map(|x| x.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        json!(pdir)
    };
    Ok(json!({ "cwd": root.to_string_lossy(), "subdir": rel, "parent": parent, "entries": dirs }))
}

pub async fn repo_read_file(root: &Path, rel: &str, server_home: &Path) -> RpcResult<Value> {
    let root_owned = root.to_path_buf();
    let rel_owned = rel.to_string();
    let server_home_owned = server_home.to_path_buf();
    tokio::task::spawn_blocking(move || {
        repo_read_file_blocking(&root_owned, &rel_owned, &server_home_owned)
    })
    .await
    .map_err(RpcError::internal)?
}

fn repo_read_file_blocking(root: &Path, rel: &str, server_home: &Path) -> RpcResult<Value> {
    let root = std::fs::canonicalize(root)
        .map_err(|e| RpcError::not_found(format!("工程目录不存在: {}", e)))?;
    if crate::workspace::is_inside_server_home(&root, server_home) {
        return Err(RpcError::forbidden("不允许读取服务端数据目录"));
    }
    if crate::drivers::has_sensitive_dir_component(&root) {
        return Err(RpcError::forbidden("不允许读取敏感或 .git 目录"));
    }
    let r = rel.trim();
    if r.is_empty() {
        return Err(RpcError::forbidden("不允许读取该路径"));
    }
    let rel_path = Path::new(r);
    if rel_path.is_absolute()
        || rel_path.components().any(|c| {
            matches!(
                c,
                std::path::Component::RootDir | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(RpcError::forbidden("不允许读取绝对路径"));
    }
    let joined = root.join(rel_path);
    let canon = std::fs::canonicalize(&joined)
        .map_err(|e| RpcError::forbidden(format!("cannot resolve path '{}': {}", r, e)))?;
    if !canon.starts_with(&root) {
        return Err(RpcError::forbidden("路径越界不允许"));
    }
    if crate::workspace::is_inside_server_home(&canon, server_home) {
        return Err(RpcError::forbidden("不允许读取服务端数据目录"));
    }
    if crate::drivers::has_sensitive_dir_component(&canon) {
        return Err(RpcError::forbidden("不允许读取敏感或 .git 目录"));
    }
    let content =
        crate::drivers::read_workspace_file(&root.to_string_lossy(), &canon.to_string_lossy())
            .map_err(RpcError::forbidden)?;
    let total_bytes = content.len();
    let max_chars = 512 * 1024;
    let (text, truncated) = if content.len() > max_chars {
        (truncate_chars(&content, max_chars), true)
    } else {
        (content, false)
    };
    let lines = text.lines().count();
    Ok(
        json!({ "path": r, "content": text, "truncated": truncated, "totalBytes": total_bytes, "lines": lines }),
    )
}

pub fn validate_branch_name_syntax(raw: &str) -> RpcResult<String> {
    let name = raw.trim();
    if name.is_empty() || name.len() > 200 {
        return Err(RpcError::invalid("分支名称不能为空且长度不能超过 200 字符")
            .with_reason("invalid_branch_name"));
    }
    if name.starts_with('-') {
        return Err(RpcError::invalid("分支名称不能以 '-' 开头（禁止参数注入）")
            .with_reason("invalid_branch_name"));
    }
    if name == "HEAD"
        || name == "@"
        || name.starts_with('/')
        || name.ends_with('/')
        || name.starts_with('.')
        || name.ends_with('.')
        || name.ends_with(".lock")
        || name.contains("..")
        || name.contains("@{")
        || name.contains("//")
    {
        return Err(RpcError::invalid(format!("非法的 Git 分支名称: {}", name))
            .with_reason("invalid_branch_name"));
    }
    if name.chars().any(|c| {
        c.is_ascii_control()
            || c.is_whitespace()
            || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    }) {
        return Err(RpcError::invalid(format!("分支名称包含非法字符: {}", name))
            .with_reason("invalid_branch_name"));
    }
    for seg in name.split('/') {
        if seg.is_empty() || seg.starts_with('.') || seg.ends_with(".lock") {
            return Err(
                RpcError::invalid(format!("非法的 Git 分支路径段: {}", name))
                    .with_reason("invalid_branch_name"),
            );
        }
    }
    Ok(name.to_string())
}

async fn validate_branch_name_with_runner(
    runner: &impl CommandRunner,
    cwd: &Path,
    raw: &str,
) -> RpcResult<String> {
    let name = validate_branch_name_syntax(raw)?;
    let (code, _, _) = runner
        .run_git(cwd, &["check-ref-format", "--branch", &name], 5_000)
        .await;
    if code != 0 {
        return Err(RpcError::invalid(format!("Git 拒绝该分支名称: {}", name))
            .with_reason("invalid_branch_name"));
    }
    Ok(name)
}

pub fn validate_remote_name(raw: &str) -> RpcResult<String> {
    let name = raw.trim();
    if name.is_empty() || name.len() > 128 || name.starts_with('-') {
        return Err(RpcError::invalid(format!("非法的 Git 远端名称: {}", raw))
            .with_reason("invalid_remote_name"));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'))
    {
        return Err(RpcError::invalid(format!("远端名称包含非法字符: {}", name))
            .with_reason("invalid_remote_name"));
    }
    Ok(name.to_string())
}

pub fn is_protected_branch_name(branch: &str) -> bool {
    matches!(branch.trim(), "main" | "master" | "HEAD")
}

/// Parses a Git remote URL into `(provider, repo_slug, sanitized_url)`.
/// `provider` is `"github"`, `"gitlab"`, or `"unknown"`.
pub fn parse_remote_provider(raw_url: &str) -> (String, Option<String>, String) {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return ("unknown".into(), None, String::new());
    }

    let (host, path_part, sanitized) = if let Ok(mut parsed) = reqwest::Url::parse(trimmed) {
        let host = parsed.host_str().unwrap_or("").to_lowercase();
        let path = parsed.path().trim_start_matches('/').to_string();
        if !parsed.username().is_empty() || parsed.password().is_some() {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
        }
        (host, path, parsed.to_string())
    } else if let Some((left, right)) = trimmed.split_once(':') {
        // SCP-like syntax: git@github.com:owner/repo.git
        if !left.contains('/') && !left.is_empty() && !right.is_empty() {
            let host = left
                .rsplit_once('@')
                .map(|(_, h)| h)
                .unwrap_or(left)
                .to_lowercase();
            (
                host,
                right.trim_start_matches('/').to_string(),
                trimmed.to_string(),
            )
        } else {
            return ("unknown".into(), None, trimmed.to_string());
        }
    } else {
        return ("unknown".into(), None, trimmed.to_string());
    };

    if host.is_empty() {
        return ("unknown".into(), None, sanitized);
    }

    let slug = path_part
        .trim_matches('/')
        .strip_suffix(".git")
        .unwrap_or_else(|| path_part.trim_matches('/'))
        .to_string();
    let repo_slug = if slug.contains('/') && !slug.is_empty() {
        Some(slug)
    } else {
        None
    };

    let provider =
        if host == "github.com" || host.ends_with(".github.com") || host.contains("github") {
            "github"
        } else if host == "gitlab.com" || host.ends_with(".gitlab.com") || host.contains("gitlab") {
            "gitlab"
        } else {
            "unknown"
        };

    (provider.to_string(), repo_slug, sanitized)
}

#[derive(Debug, Default, PartialEq, Eq)]
struct PorcelainV2Status {
    oid: Option<String>,
    branch: Option<String>,
    detached: bool,
    ahead_behind: Option<(i64, i64)>,
    dirty_count: i64,
    untracked_count: i64,
    staged_count: i64,
    unstaged_count: i64,
}

fn parse_porcelain_v2_status(status_out: &str) -> PorcelainV2Status {
    let parts: Vec<&str> = status_out.split('\0').collect();
    let mut i = 0usize;
    let mut oid: Option<String> = None;
    let mut raw_head: Option<String> = None;
    let mut ahead_behind: Option<(i64, i64)> = None;
    let mut dirty = 0i64;
    let mut untracked = 0i64;
    let mut staged = 0i64;
    let mut unstaged = 0i64;

    while i < parts.len() {
        let entry = parts[i];
        i += 1;
        if entry.is_empty() {
            continue;
        }
        if let Some(rest) = entry.strip_prefix("# ") {
            if let Some(val) = rest.strip_prefix("branch.oid ") {
                let v = val.trim();
                if !v.is_empty() {
                    oid = Some(v.to_string());
                }
            } else if let Some(val) = rest.strip_prefix("branch.head ") {
                let v = val.trim();
                if !v.is_empty() {
                    raw_head = Some(v.to_string());
                }
            } else if let Some(val) = rest.strip_prefix("branch.ab ") {
                let mut toks = val.split_whitespace();
                let parsed_ab = toks.next().zip(toks.next()).and_then(|(a_tok, b_tok)| {
                    let ahead = a_tok.strip_prefix('+')?.parse::<i64>().ok()?;
                    let behind = b_tok.strip_prefix('-')?.parse::<i64>().ok()?;
                    Some((ahead, behind))
                });
                if parsed_ab.is_some() {
                    ahead_behind = parsed_ab;
                }
            }
            continue;
        }

        if entry.starts_with("? ") {
            dirty += 1;
            untracked += 1;
            unstaged += 1;
            continue;
        }

        if entry.starts_with("! ") {
            continue;
        }

        let is_rename_or_copy = entry.starts_with("2 ");
        if is_rename_or_copy && i < parts.len() {
            // Skip trailing NUL-separated origPath so renames/copies are not double-counted.
            i += 1;
        }

        if (entry.starts_with("1 ") || is_rename_or_copy || entry.starts_with("u "))
            && entry.len() >= 4
        {
            dirty += 1;
            let bytes = entry.as_bytes();
            let x = bytes[2];
            let y = bytes[3];
            if x != b'.' && x != b' ' {
                staged += 1;
            }
            if y != b'.' && y != b' ' {
                unstaged += 1;
            }
        }
    }

    let (branch, detached) = match raw_head.as_deref() {
        Some("(detached)") => (None, oid.as_deref().is_some_and(|o| o != "(initial)")),
        Some(name) if !name.is_empty() => (Some(name.to_string()), false),
        _ => (None, false),
    };

    PorcelainV2Status {
        oid,
        branch,
        detached,
        ahead_behind,
        dirty_count: dirty,
        untracked_count: untracked,
        staged_count: staged,
        unstaged_count: unstaged,
    }
}

fn parse_remote_v(out: &str) -> (Option<String>, Option<String>) {
    let mut first: Option<(String, Option<String>)> = None;
    let mut origin: Option<(String, Option<String>)> = None;

    for raw_line in out.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((name, rest)) = line.split_once('\t') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let rest = rest.trim();
        let fetch_url = if let Some(url) = rest.strip_suffix(" (fetch)") {
            let url = url.trim();
            if url.is_empty() {
                None
            } else {
                Some(url.to_string())
            }
        } else if rest.ends_with(" (push)") {
            continue;
        } else if !rest.is_empty() {
            Some(rest.to_string())
        } else {
            None
        };

        if name == "origin" {
            if origin.is_none() {
                origin = Some((name.to_string(), fetch_url));
            }
        } else if first.is_none() {
            first = Some((name.to_string(), fetch_url));
        }
    }

    match origin.or(first) {
        Some((name, url)) => (Some(name), url),
        None => (None, None),
    }
}

fn resolve_default_target_branch(for_each_ref_out: &str, remote: &str) -> String {
    let mut refs: Vec<(&str, &str)> = Vec::new();
    for raw_line in for_each_ref_out.lines() {
        let line = raw_line.trim_end_matches(['\r', '\n']);
        if line.trim().is_empty() {
            continue;
        }
        let (refname, symref) = match line.split_once('\t') {
            Some((r, s)) => (r.trim(), s.trim()),
            None => (line.trim(), ""),
        };
        if !refname.is_empty() {
            refs.push((refname, symref));
        }
    }

    let remote_head = format!("refs/remotes/{}/HEAD", remote);
    if let Some((_, symref)) = refs.iter().find(|(r, _)| *r == remote_head) {
        let prefix = format!("{}/", remote);
        let stripped = symref.strip_prefix(&prefix).unwrap_or(symref);
        if !stripped.is_empty() {
            return stripped.to_string();
        }
    }

    let remote_main = format!("refs/remotes/{}/main", remote);
    let remote_master = format!("refs/remotes/{}/master", remote);
    let candidates = [
        ("refs/heads/main", "main"),
        (remote_main.as_str(), "main"),
        ("refs/heads/master", "master"),
        (remote_master.as_str(), "master"),
    ];
    for (ref_name, branch_name) in candidates {
        if refs.iter().any(|(r, _)| *r == ref_name) {
            return branch_name.to_string();
        }
    }

    "main".to_string()
}

pub async fn repo_branch_info(cwd: &Path, task_hint: Option<&str>) -> RpcResult<RepoBranchInfo> {
    repo_branch_info_with_runner(&TokioCommandRunner, cwd, task_hint).await
}

async fn repo_branch_info_with_runner(
    runner: &impl CommandRunner,
    cwd: &Path,
    task_hint: Option<&str>,
) -> RpcResult<RepoBranchInfo> {
    let ((status_code, status_out, _), (remote_code, remote_out, _), (refs_code, refs_out, _)) = tokio::join!(
        runner.run_git(
            cwd,
            &[
                "status",
                "--porcelain=v2",
                "--branch",
                "-z",
                "--untracked-files=all",
            ],
            15_000,
        ),
        runner.run_git(cwd, &["remote", "-v"], 5_000),
        runner.run_git(
            cwd,
            &[
                "for-each-ref",
                "--format=%(refname)%09%(symref:short)",
                "refs/heads/main",
                "refs/heads/master",
                "refs/remotes/*/HEAD",
                "refs/remotes/*/main",
                "refs/remotes/*/master",
            ],
            5_000,
        ),
    );

    if status_code != 0 && !is_git_repo_with_runner(runner, cwd).await {
        return Ok(RepoBranchInfo {
            is_git_repo: false,
            branch: None,
            detached: false,
            default_target_branch: "main".into(),
            dirty_count: 0,
            staged_count: 0,
            unstaged_count: 0,
            ahead: 0,
            behind: 0,
            remote_name: None,
            remote_url: None,
            provider: "unknown".into(),
            repo_slug: None,
            suggested_branch: None,
        });
    }

    let parsed = if status_code == 0 {
        parse_porcelain_v2_status(&status_out)
    } else {
        PorcelainV2Status::default()
    };

    let (remote_name, raw_remote_url) = if remote_code == 0 {
        parse_remote_v(&remote_out)
    } else {
        (None, None)
    };

    let effective_remote = remote_name.as_deref().unwrap_or("origin");
    let default_target_branch = if refs_code == 0 {
        resolve_default_target_branch(&refs_out, effective_remote)
    } else {
        "main".to_string()
    };

    let (provider, repo_slug, remote_url) = match raw_remote_url.as_deref() {
        Some(u) => {
            let (p, slug, clean) = parse_remote_provider(u);
            (p, slug, Some(clean))
        }
        None => ("unknown".to_string(), None, None),
    };

    let (ahead, behind) = match (
        !parsed.detached && parsed.branch.is_some(),
        parsed.ahead_behind,
    ) {
        (true, Some(ab)) => ab,
        _ => {
            let target_ref = format!("{}/{}", effective_remote, default_target_branch);
            let (t_c, t_o, _) = runner
                .run_git(
                    cwd,
                    &[
                        "rev-list",
                        "--left-right",
                        "--count",
                        &format!("{}...HEAD", target_ref),
                    ],
                    5_000,
                )
                .await;
            if t_c == 0 {
                parse_ahead_behind(&t_o)
            } else {
                (0, 0)
            }
        }
    };

    let suggested_branch = if parsed.detached {
        let suffix = task_hint
            .map(sanitize_ref_segment)
            .filter(|s| !s.is_empty() && s != "unknown")
            .unwrap_or_else(|| match parsed.oid.as_deref() {
                Some(oid) if !oid.is_empty() && oid != "(initial)" => oid.chars().take(7).collect(),
                _ => "changes".to_string(),
            });
        Some(format!("workstation/{}", suffix))
    } else {
        parsed.branch.clone()
    };

    Ok(RepoBranchInfo {
        is_git_repo: true,
        branch: parsed.branch,
        detached: parsed.detached,
        default_target_branch,
        dirty_count: parsed.dirty_count,
        staged_count: parsed.staged_count,
        unstaged_count: parsed.unstaged_count,
        ahead,
        behind,
        remote_name,
        remote_url,
        provider,
        repo_slug,
        suggested_branch,
    })
}

fn parse_ahead_behind(out: &str) -> (i64, i64) {
    let mut parts = out.split_whitespace();
    let behind = parts
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let ahead = parts
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    (ahead, behind)
}

pub async fn repo_commit(cwd: &Path, req: &RepoCommitRequest) -> RpcResult<RepoCommitResponse> {
    repo_commit_with_options(cwd, req, GitTrustOptions::default()).await
}

pub async fn repo_commit_with_options(
    cwd: &Path,
    req: &RepoCommitRequest,
    trust: GitTrustOptions,
) -> RpcResult<RepoCommitResponse> {
    repo_commit_with_runner_and_options(&TokioCommandRunner, cwd, req, trust).await
}

#[cfg(test)]
async fn repo_commit_with_runner(
    runner: &impl CommandRunner,
    cwd: &Path,
    req: &RepoCommitRequest,
) -> RpcResult<RepoCommitResponse> {
    repo_commit_with_runner_and_options(runner, cwd, req, GitTrustOptions::default()).await
}

async fn repo_commit_with_runner_and_options(
    runner: &impl CommandRunner,
    cwd: &Path,
    req: &RepoCommitRequest,
    trust: GitTrustOptions,
) -> RpcResult<RepoCommitResponse> {
    if !is_git_repo_with_runner(runner, cwd).await {
        return Err(
            RpcError::invalid("workspace is not a git repository").with_reason("not_git_repo")
        );
    }
    let message = req.message.trim();
    if message.is_empty() {
        return Err(
            RpcError::invalid("提交信息 message 不能为空").with_reason("empty_commit_message")
        );
    }

    // Validate explicit paths first before any git state mutation.
    let mut clean_paths = Vec::with_capacity(req.paths.len());
    for raw_p in &req.paths {
        clean_paths.push(validate_repo_rel_path(cwd, raw_p)?);
    }

    let (sym_code, sym_out, _) = runner
        .run_git(cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"], 5_000)
        .await;
    let current_branch = if sym_code == 0 && !sym_out.trim().is_empty() {
        Some(sym_out.trim().to_string())
    } else {
        None
    };

    let requested_branch = match req
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(b) => Some(validate_branch_name_with_runner(runner, cwd, b).await?),
        None => None,
    };

    if current_branch.is_none() && requested_branch.is_none() {
        return Err(RpcError::invalid(
            "当前处于 Detached HEAD 状态，提交时必须指定新分支名 branch",
        )
        .with_reason("detached_head_branch_required"));
    }

    // Stage files according to paths / stageAll before checking for staged diff.
    let stage_all = req.stage_all.unwrap_or(clean_paths.is_empty());
    if !clean_paths.is_empty() {
        let mut args: Vec<&str> = vec!["add", "--"];
        for p in &clean_paths {
            args.push(p.as_str());
        }
        let (code, _, err) = runner.run_git(cwd, &args, 30_000).await;
        if code != 0 {
            return Err(RpcError::new(
                "WORKSPACE_ERROR",
                format!("git add failed: {}", err.trim()),
            ));
        }
    } else if stage_all {
        let (code, _, err) = runner
            .run_git(
                cwd,
                &[
                    "add",
                    "-A",
                    "--",
                    ".",
                    ":(exclude).workstation",
                    ":(exclude).workbench",
                ],
                30_000,
            )
            .await;
        if code != 0 {
            return Err(RpcError::new(
                "WORKSPACE_ERROR",
                format!("git add -A failed: {}", err.trim()),
            ));
        }
    }

    // Ensure there is something staged to commit before creating a branch or committing.
    let (staged_code, staged_names, _) = runner
        .run_git(
            cwd,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--cached",
                "--name-only",
                "-z",
            ],
            15_000,
        )
        .await;
    let committed_files = if staged_code == 0 {
        staged_names.split('\0').filter(|s| !s.is_empty()).count()
    } else {
        0
    };
    if committed_files == 0 {
        return Err(RpcError::invalid("没有可提交的已暂存改动").with_reason("nothing_to_commit"));
    }

    let mut created_branch = false;
    let active_branch = if let Some(target_branch) = requested_branch {
        if current_branch.as_deref() == Some(target_branch.as_str()) {
            target_branch
        } else {
            let (exists_code, _, _) = runner
                .run_git(
                    cwd,
                    &[
                        "show-ref",
                        "--verify",
                        "--quiet",
                        &format!("refs/heads/{}", target_branch),
                    ],
                    5_000,
                )
                .await;
            if exists_code == 0 {
                return Err(RpcError::conflict(
                    "BRANCH_EXISTS",
                    format!("分支 '{}' 已存在，请换一个分支名", target_branch),
                )
                .with_reason("branch_already_exists"));
            }
            let (cb_code, _, cb_err) = runner
                .run_git(cwd, &["checkout", "-b", &target_branch], 15_000)
                .await;
            if cb_code != 0 {
                return Err(RpcError::new(
                    "WORKSPACE_ERROR",
                    format!(
                        "git checkout -b {} failed: {}",
                        target_branch,
                        cb_err.trim()
                    ),
                ));
            }
            created_branch = true;
            target_branch
        }
    } else {
        current_branch.unwrap_or_default()
    };

    let (commit_code, _, commit_err) = runner
        .run_git_with_profile(
            cwd,
            &["commit", "-m", message],
            &[],
            GitCommandProfile::commit(trust.allow_hooks),
            30_000,
        )
        .await;
    if commit_code != 0 {
        return Err(RpcError::new(
            "GIT_COMMIT_ERROR",
            format!("git commit failed: {}", commit_err.trim()),
        ));
    }

    let (_, sha_out, _) = runner.run_git(cwd, &["rev-parse", "HEAD"], 5_000).await;
    let commit_sha = sha_out.trim().to_string();
    let short_sha = commit_sha.chars().take(7).collect();

    Ok(RepoCommitResponse {
        ok: true,
        branch: active_branch,
        commit_sha,
        short_sha,
        message: message.to_string(),
        created_branch,
        committed_files,
    })
}

pub async fn repo_push(cwd: &Path, req: &RepoPushRequest) -> RpcResult<RepoPushResponse> {
    repo_push_with_options(cwd, req, GitTrustOptions::default()).await
}

pub async fn repo_push_with_options(
    cwd: &Path,
    req: &RepoPushRequest,
    trust: GitTrustOptions,
) -> RpcResult<RepoPushResponse> {
    repo_push_with_runner_and_options(&TokioCommandRunner, cwd, req, trust).await
}

#[cfg(test)]
async fn repo_push_with_runner(
    runner: &impl CommandRunner,
    cwd: &Path,
    req: &RepoPushRequest,
) -> RpcResult<RepoPushResponse> {
    repo_push_with_runner_and_options(runner, cwd, req, GitTrustOptions::default()).await
}

async fn repo_push_with_runner_and_options(
    runner: &impl CommandRunner,
    cwd: &Path,
    req: &RepoPushRequest,
    trust: GitTrustOptions,
) -> RpcResult<RepoPushResponse> {
    if !is_git_repo_with_runner(runner, cwd).await {
        return Err(
            RpcError::invalid("workspace is not a git repository").with_reason("not_git_repo")
        );
    }
    if req.force == Some(true) || req.force_with_lease == Some(true) {
        return Err(
            RpcError::forbidden("安全策略严禁 force push（--force / --force-with-lease）")
                .with_reason("force_push_forbidden"),
        );
    }

    let remote = validate_remote_name(req.remote.as_deref().unwrap_or("origin"))?;

    let (sym_code, sym_out, _) = runner
        .run_git(cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"], 5_000)
        .await;
    let current_branch = if sym_code == 0 && !sym_out.trim().is_empty() {
        Some(sym_out.trim().to_string())
    } else {
        None
    };

    let branch = match req
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(b) => validate_branch_name_with_runner(runner, cwd, b).await?,
        None => current_branch.ok_or_else(|| {
            RpcError::invalid("当前处于 Detached HEAD 状态，请先提交到命名分支后再推送")
                .with_reason("detached_head")
        })?,
    };

    if is_protected_branch_name(&branch) {
        return Err(RpcError::forbidden(format!(
            "禁止直接推送受保护分支 '{}'，请创建特性分支并通过 Draft PR/MR 交付",
            branch
        ))
        .with_reason("protected_branch"));
    }

    let (code, out, err) = runner
        .run_git_with_profile(
            cwd,
            &["push", "-u", &remote, &branch],
            &[],
            GitCommandProfile::push(trust.allow_hooks, trust.allow_custom_ssh_command),
            60_000,
        )
        .await;
    if code != 0 {
        let combined = format!("{}\n{}", err.trim(), out.trim());
        let lower = combined.to_lowercase();
        if lower.contains("non-fast-forward")
            || lower.contains("fetch first")
            || lower.contains("[rejected]")
        {
            return Err(RpcError::conflict(
                "PUSH_REJECTED",
                format!(
                    "远端拒绝非快进推送（已安全中止，绝不强制推送）。请先 git pull --rebase 后重试：{}",
                    err.trim()
                ),
            )
            .with_reason("non_fast_forward"));
        }
        return Err(RpcError::new(
            "GIT_PUSH_ERROR",
            format!("git push 失败: {}", err.trim()),
        ));
    }

    let output = if !err.trim().is_empty() {
        err.trim().to_string()
    } else {
        out.trim().to_string()
    };

    Ok(RepoPushResponse {
        ok: true,
        upstream: format!("{}/{}", remote, branch),
        remote,
        branch,
        output,
    })
}

fn parse_pr_url_and_number(stdout: &str) -> (String, Option<i64>) {
    let url = stdout
        .split_whitespace()
        .find(|tok| {
            (tok.starts_with("https://") || tok.starts_with("http://")) && tok.contains("/pull/")
        })
        .or_else(|| stdout.lines().rev().map(str::trim).find(|l| !l.is_empty()))
        .unwrap_or("")
        .to_string();

    let number = url
        .rsplit("/pull/")
        .next()
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .and_then(|n| n.parse::<i64>().ok());

    (url, number)
}

const GH_LIST_CHECK_TIMEOUT_MS: u64 = 30_000;
const GH_DIFF_TIMEOUT_MS: u64 = 60_000;
const GH_PR_JSON_FIELDS: &str = "number,title,state,isDraft,headRefName,baseRefName,url,author,body,headRefOid,updatedAt,statusCheckRollup";

fn is_gh_auth_error(stderr: &str, stdout: &str) -> bool {
    let lower = format!("{}\n{}", stderr, stdout).to_lowercase();
    lower.contains("gh auth login")
        || lower.contains("not logged into any github")
        || lower.contains("authentication")
        || lower.contains("token")
        || lower.contains("401")
}

async fn run_gh_checked(
    runner: &impl CommandRunner,
    cwd: &Path,
    args: &[&str],
    timeout_ms: u64,
    op_label: &str,
    allow_nonzero_json_array: bool,
) -> RpcResult<(String, String)> {
    let (success, stdout, stderr) = match runner.run_gh(cwd, args, timeout_ms).await {
        GhCommandOutcome::Output {
            success,
            stdout,
            stderr,
        } => (success, stdout, stderr),
        GhCommandOutcome::NotFound => {
            return Err(RpcError::new(
                "GH_CLI_UNAVAILABLE",
                "未找到 `gh` CLI，请安装 GitHub CLI 并运行 `gh auth login` 后重试",
            )
            .with_reason("gh_not_found"));
        }
        GhCommandOutcome::SpawnError(e) => {
            return Err(RpcError::new(
                "GITHUB_PR_ERROR",
                format!("启动 gh CLI 失败: {}", e),
            ));
        }
        GhCommandOutcome::TimedOut => {
            return Err(RpcError::new(
                "GH_TIMEOUT",
                format!("{} 执行超时，请检查网络或运行 `gh auth login`", op_label),
            )
            .with_reason("gh_timeout"));
        }
    };

    if !success {
        if allow_nonzero_json_array {
            let trimmed = stdout.trim();
            if trimmed.starts_with('[') && serde_json::from_str::<Value>(trimmed).is_ok() {
                return Ok((stdout, stderr));
            }
        }
        if is_gh_auth_error(&stderr, &stdout) {
            return Err(RpcError::new(
                "GH_AUTH_REQUIRED",
                format!(
                    "gh CLI 未登录或凭据失效，请先在终端运行 `gh auth login` 后重试：{}",
                    stderr.trim()
                ),
            )
            .with_reason("gh_auth_required"));
        }
        return Err(RpcError::new(
            "GITHUB_PR_ERROR",
            format!("{} 失败: {}", op_label, stderr.trim()),
        ));
    }

    Ok((stdout, stderr))
}

fn normalize_github_pr_state(state: &str) -> String {
    match state.trim().to_ascii_lowercase().as_str() {
        "open" | "opened" => "open".to_string(),
        "merged" => "merged".to_string(),
        "closed" => "closed".to_string(),
        other if !other.is_empty() => other.to_string(),
        _ => "open".to_string(),
    }
}

fn normalize_github_check_status(bucket: &str, state: &str, conclusion: &str) -> String {
    let b = bucket.trim().to_ascii_lowercase();
    match b.as_str() {
        "pass" | "skipping" => return "pass".to_string(),
        "fail" | "cancel" => return "fail".to_string(),
        "pending" => return "pending".to_string(),
        _ => {}
    }
    let c = conclusion.trim().to_ascii_lowercase();
    match c.as_str() {
        "success" | "neutral" | "skipped" => return "pass".to_string(),
        "failure" | "timed_out" | "cancelled" | "action_required" | "startup_failure" | "stale" => {
            return "fail".to_string();
        }
        _ => {}
    }
    let s = state.trim().to_ascii_lowercase();
    match s.as_str() {
        "success" | "pass" | "completed" => "pass".to_string(),
        "failure" | "error" | "fail" | "cancelled" | "timed_out" => "fail".to_string(),
        _ => "pending".to_string(),
    }
}

fn summarize_rollup_checks(rollup: Option<&Value>) -> (i64, i64, i64, i64, String) {
    let Some(arr) = rollup.and_then(Value::as_array) else {
        return (0, 0, 0, 0, "none".to_string());
    };
    let mut passed = 0i64;
    let mut failed = 0i64;
    let mut pending = 0i64;
    for item in arr {
        let bucket = item.get("bucket").and_then(Value::as_str).unwrap_or("");
        let state = item
            .get("state")
            .or_else(|| item.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let conclusion = item.get("conclusion").and_then(Value::as_str).unwrap_or("");
        match normalize_github_check_status(bucket, state, conclusion).as_str() {
            "pass" => passed += 1,
            "fail" => failed += 1,
            _ => pending += 1,
        }
    }
    let total = passed + failed + pending;
    let ci_status = if total == 0 {
        "none"
    } else if failed > 0 {
        "fail"
    } else if pending > 0 {
        "pending"
    } else {
        "pass"
    };
    (passed, failed, pending, total, ci_status.to_string())
}

fn parse_github_pr_item(v: &Value) -> GithubPrItem {
    let number = v.get("number").and_then(Value::as_i64).unwrap_or(0);
    let author = v
        .get("author")
        .and_then(|a| {
            a.get("login")
                .or_else(|| a.get("name"))
                .and_then(Value::as_str)
                .or_else(|| a.as_str())
        })
        .unwrap_or("")
        .to_string();
    let (checks_passed, checks_failed, checks_pending, checks_total, ci_status) =
        summarize_rollup_checks(v.get("statusCheckRollup"));
    GithubPrItem {
        iid: number,
        number,
        title: v
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        state: normalize_github_pr_state(v.get("state").and_then(Value::as_str).unwrap_or("open")),
        source_branch: v
            .get("headRefName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        target_branch: v
            .get("baseRefName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        web_url: v
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        author,
        draft: v.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
        description: truncate_chars(v.get("body").and_then(Value::as_str).unwrap_or(""), 4000)
            .to_string(),
        head_sha: v
            .get("headRefOid")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        updated_at: v
            .get("updatedAt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        ci_status,
        checks_passed,
        checks_failed,
        checks_pending,
        checks_total,
    }
}

fn parse_unified_diff_to_files(raw_patch: &str) -> (Vec<DiffFileEntry>, String, Value) {
    let mut files = Vec::new();
    let mut sections: Vec<String> = Vec::new();
    let mut current = String::new();
    for line in raw_patch.lines() {
        if line.starts_with("diff --git ") && !current.is_empty() {
            sections.push(std::mem::take(&mut current));
        }
        current.push_str(line);
        current.push('\n');
    }
    if !current.is_empty() {
        sections.push(current);
    }

    for section in sections.iter().take(200) {
        let mut header_old = String::new();
        let mut header_new = String::new();
        let mut is_new = false;
        let mut is_del = false;
        for line in section.lines() {
            if let Some(rest) = line.strip_prefix("diff --git ") {
                let mut parts = rest.split_whitespace();
                if let Some(a) = parts.next() {
                    header_old = a.strip_prefix("a/").unwrap_or(a).to_string();
                }
                if let Some(b) = parts.next() {
                    header_new = b.strip_prefix("b/").unwrap_or(b).to_string();
                }
            } else if line.starts_with("new file mode ") || line == "--- /dev/null" {
                is_new = true;
            } else if line.starts_with("deleted file mode ") || line == "+++ /dev/null" {
                is_del = true;
            } else if let Some(p) = line.strip_prefix("+++ b/") {
                header_new = p.to_string();
            } else if let Some(p) = line.strip_prefix("--- a/") {
                header_old = p.to_string();
            } else if line.starts_with("@@") {
                break;
            }
        }
        let path = if !header_new.is_empty() {
            header_new.clone()
        } else {
            header_old.clone()
        };
        if path.is_empty() {
            continue;
        }
        let (old_c, new_c, adds, dels) = crate::gitlab::expand_patch(section);
        let status = if is_new {
            "added"
        } else if is_del {
            "deleted"
        } else {
            "modified"
        };
        files.push(DiffFileEntry {
            path,
            old_path: if header_old.is_empty() {
                None
            } else {
                Some(header_old)
            },
            status: status.into(),
            old_content: if is_new { String::new() } else { old_c },
            new_content: if is_del { String::new() } else { new_c },
            additions: adds,
            deletions: dels,
            staged: false,
            unstaged: false,
        });
    }

    let total_adds: i64 = files.iter().map(|f| f.additions).sum();
    let total_dels: i64 = files.iter().map(|f| f.deletions).sum();
    let max_patch_bytes = 4 * 1024 * 1024;
    let mut patch = raw_patch.to_string();
    let truncated = patch.len() > max_patch_bytes;
    if truncated {
        let mut end = max_patch_bytes;
        while !patch.is_char_boundary(end) && end > 0 {
            end -= 1;
        }
        patch.truncate(end);
    }
    let summary = json!({
        "files": files.len(),
        "additions": total_adds,
        "deletions": total_dels,
        "truncated": truncated,
    });
    (files, patch, summary)
}

pub async fn github_list_prs(
    cwd: &Path,
    state: Option<&str>,
    limit: Option<i64>,
) -> RpcResult<GithubListPrsResponse> {
    github_list_prs_with_runner(&TokioCommandRunner, cwd, state, limit).await
}

async fn github_list_prs_with_runner(
    runner: &impl CommandRunner,
    cwd: &Path,
    state: Option<&str>,
    limit: Option<i64>,
) -> RpcResult<GithubListPrsResponse> {
    if !is_git_repo_with_runner(runner, cwd).await {
        return Err(
            RpcError::invalid("workspace is not a git repository").with_reason("not_git_repo")
        );
    }
    let gh_state = match state
        .map(str::trim)
        .unwrap_or("open")
        .to_ascii_lowercase()
        .as_str()
    {
        "opened" | "open" | "" => "open",
        "merged" => "merged",
        "closed" => "closed",
        "all" => "all",
        other => {
            return Err(RpcError::invalid(format!(
                "unsupported PR state '{}'; expected open, merged, closed, or all",
                other
            )));
        }
    };
    let lim = limit.unwrap_or(30).clamp(1, 100).to_string();
    let (stdout, _) = run_gh_checked(
        runner,
        cwd,
        &[
            "pr",
            "list",
            "--state",
            gh_state,
            "--limit",
            &lim,
            "--json",
            GH_PR_JSON_FIELDS,
        ],
        GH_LIST_CHECK_TIMEOUT_MS,
        "gh pr list",
        false,
    )
    .await?;

    let arr: Value = serde_json::from_str(&stdout).map_err(|e| {
        RpcError::new(
            "GITHUB_PR_ERROR",
            format!("解析 gh pr list JSON 失败: {}", e),
        )
    })?;
    let prs: Vec<GithubPrItem> = arr
        .as_array()
        .map(|items| items.iter().map(parse_github_pr_item).collect())
        .unwrap_or_default();
    let repo = prs.first().and_then(|p| {
        p.web_url
            .strip_prefix("https://github.com/")
            .or_else(|| p.web_url.strip_prefix("http://github.com/"))
            .and_then(|rest| {
                let mut segs = rest.split('/');
                let owner = segs.next()?;
                let name = segs.next()?;
                if !owner.is_empty() && !name.is_empty() {
                    Some(format!("{}/{}", owner, name))
                } else {
                    None
                }
            })
    });
    Ok(GithubListPrsResponse { prs, repo })
}

pub async fn github_get_pr(cwd: &Path, number: i64) -> RpcResult<GithubPrItem> {
    github_get_pr_with_runner(&TokioCommandRunner, cwd, number).await
}

async fn github_get_pr_with_runner(
    runner: &impl CommandRunner,
    cwd: &Path,
    number: i64,
) -> RpcResult<GithubPrItem> {
    if number <= 0 {
        return Err(RpcError::invalid("PR number must be a positive integer"));
    }
    if !is_git_repo_with_runner(runner, cwd).await {
        return Err(
            RpcError::invalid("workspace is not a git repository").with_reason("not_git_repo")
        );
    }
    let num_s = number.to_string();
    let (stdout, _) = run_gh_checked(
        runner,
        cwd,
        &["pr", "view", &num_s, "--json", GH_PR_JSON_FIELDS],
        GH_LIST_CHECK_TIMEOUT_MS,
        "gh pr view",
        false,
    )
    .await?;
    let v: Value = serde_json::from_str(&stdout).map_err(|e| {
        RpcError::new(
            "GITHUB_PR_ERROR",
            format!("解析 gh pr view JSON 失败: {}", e),
        )
    })?;
    Ok(parse_github_pr_item(&v))
}

pub async fn github_get_pr_diff(
    cwd: &Path,
    number: i64,
) -> RpcResult<(Vec<DiffFileEntry>, String, Value)> {
    github_get_pr_diff_with_runner(&TokioCommandRunner, cwd, number).await
}

async fn github_get_pr_diff_with_runner(
    runner: &impl CommandRunner,
    cwd: &Path,
    number: i64,
) -> RpcResult<(Vec<DiffFileEntry>, String, Value)> {
    if number <= 0 {
        return Err(RpcError::invalid("PR number must be a positive integer"));
    }
    if !is_git_repo_with_runner(runner, cwd).await {
        return Err(
            RpcError::invalid("workspace is not a git repository").with_reason("not_git_repo")
        );
    }
    let num_s = number.to_string();
    let (stdout, _) = run_gh_checked(
        runner,
        cwd,
        &["pr", "diff", &num_s],
        GH_DIFF_TIMEOUT_MS,
        "gh pr diff",
        false,
    )
    .await?;
    Ok(parse_unified_diff_to_files(&stdout))
}

pub async fn github_get_pr_checks(cwd: &Path, number: i64) -> RpcResult<GithubPrChecksResponse> {
    github_get_pr_checks_with_runner(&TokioCommandRunner, cwd, number).await
}

async fn github_get_pr_checks_with_runner(
    runner: &impl CommandRunner,
    cwd: &Path,
    number: i64,
) -> RpcResult<GithubPrChecksResponse> {
    if number <= 0 {
        return Err(RpcError::invalid("PR number must be a positive integer"));
    }
    if !is_git_repo_with_runner(runner, cwd).await {
        return Err(
            RpcError::invalid("workspace is not a git repository").with_reason("not_git_repo")
        );
    }
    let num_s = number.to_string();
    let stdout = match run_gh_checked(
        runner,
        cwd,
        &[
            "pr",
            "checks",
            &num_s,
            "--json",
            "name,state,bucket,link,workflow,description,startedAt,completedAt",
        ],
        GH_LIST_CHECK_TIMEOUT_MS,
        "gh pr checks",
        true,
    )
    .await
    {
        Ok((out, _)) => out,
        Err(e) if e.code == "GITHUB_PR_ERROR" && e.message.to_lowercase().contains("no checks") => {
            return Ok(GithubPrChecksResponse {
                number,
                checks: Vec::new(),
                summary: GithubPrChecksSummary {
                    total: 0,
                    passed: 0,
                    failed: 0,
                    pending: 0,
                    ci_status: "none".to_string(),
                },
            });
        }
        Err(e) => return Err(e),
    };

    let arr: Value = serde_json::from_str(&stdout).map_err(|e| {
        RpcError::new(
            "GITHUB_PR_ERROR",
            format!("解析 gh pr checks JSON 失败: {}", e),
        )
    })?;
    let mut checks = Vec::new();
    let mut passed = 0i64;
    let mut failed = 0i64;
    let mut pending = 0i64;
    if let Some(items) = arr.as_array() {
        for item in items {
            let bucket = item.get("bucket").and_then(Value::as_str).unwrap_or("");
            let raw_state = item.get("state").and_then(Value::as_str).unwrap_or("");
            let status = normalize_github_check_status(bucket, raw_state, "");
            match status.as_str() {
                "pass" => passed += 1,
                "fail" => failed += 1,
                _ => pending += 1,
            }
            checks.push(GithubPrCheckItem {
                name: item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                status,
                raw_state: raw_state.to_string(),
                workflow: item
                    .get("workflow")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                description: item
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                link: item
                    .get("link")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                started_at: item
                    .get("startedAt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                completed_at: item
                    .get("completedAt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            });
        }
    }
    let total = passed + failed + pending;
    let ci_status = if total == 0 {
        "none"
    } else if failed > 0 {
        "fail"
    } else if pending > 0 {
        "pending"
    } else {
        "pass"
    };
    Ok(GithubPrChecksResponse {
        number,
        checks,
        summary: GithubPrChecksSummary {
            total,
            passed,
            failed,
            pending,
            ci_status: ci_status.to_string(),
        },
    })
}

pub async fn github_get_pr_comments(
    cwd: &Path,
    number: i64,
) -> RpcResult<GithubPrCommentsResponse> {
    github_get_pr_comments_with_runner(&TokioCommandRunner, cwd, number).await
}

async fn github_get_pr_comments_with_runner(
    runner: &impl CommandRunner,
    cwd: &Path,
    number: i64,
) -> RpcResult<GithubPrCommentsResponse> {
    if number <= 0 {
        return Err(RpcError::invalid("PR number must be a positive integer"));
    }
    if !is_git_repo_with_runner(runner, cwd).await {
        return Err(
            RpcError::invalid("workspace is not a git repository").with_reason("not_git_repo")
        );
    }

    let review_endpoint = format!(
        "repos/{{owner}}/{{repo}}/pulls/{}/comments?per_page=100",
        number
    );
    let issue_endpoint = format!(
        "repos/{{owner}}/{{repo}}/issues/{}/comments?per_page=100",
        number
    );

    let (review_out, _) = run_gh_checked(
        runner,
        cwd,
        &["api", "-X", "GET", &review_endpoint],
        GH_LIST_CHECK_TIMEOUT_MS,
        "gh api pulls/comments",
        false,
    )
    .await?;
    let (issue_out, _) = run_gh_checked(
        runner,
        cwd,
        &["api", "-X", "GET", &issue_endpoint],
        GH_LIST_CHECK_TIMEOUT_MS,
        "gh api issues/comments",
        false,
    )
    .await?;

    let mut comments = Vec::new();

    if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&review_out) {
        for item in items {
            let id = item
                .get("id")
                .map(|v| v.to_string())
                .unwrap_or_else(|| format!("review-{}", comments.len()));
            let author = item
                .get("user")
                .and_then(|u| u.get("login"))
                .and_then(Value::as_str)
                .unwrap_or("reviewer")
                .to_string();
            let body = item
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if body.is_empty() {
                continue;
            }
            let path = item
                .get("path")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let line = item
                .get("line")
                .or_else(|| item.get("original_line"))
                .and_then(Value::as_i64);
            comments.push(GithubPrCommentItem {
                id: format!("review:{id}"),
                kind: "review".to_string(),
                author,
                body: truncate_chars(&body, 2000).to_string(),
                path,
                line,
                created_at: item
                    .get("created_at")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                url: item
                    .get("html_url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            });
        }
    }

    if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&issue_out) {
        for item in items {
            let id = item
                .get("id")
                .map(|v| v.to_string())
                .unwrap_or_else(|| format!("issue-{}", comments.len()));
            let author = item
                .get("user")
                .and_then(|u| u.get("login"))
                .and_then(Value::as_str)
                .unwrap_or("commenter")
                .to_string();
            let body = item
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if body.is_empty() {
                continue;
            }
            comments.push(GithubPrCommentItem {
                id: format!("issue:{id}"),
                kind: "issue".to_string(),
                author,
                body: truncate_chars(&body, 2000).to_string(),
                path: None,
                line: None,
                created_at: item
                    .get("created_at")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                url: item
                    .get("html_url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            });
        }
    }

    comments.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
    Ok(GithubPrCommentsResponse { number, comments })
}

pub async fn github_create_draft_pr(
    cwd: &Path,
    req: &GithubCreateDraftPrRequest,
) -> RpcResult<GithubCreateDraftPrResponse> {
    github_create_draft_pr_with_runner(&TokioCommandRunner, cwd, req).await
}

async fn github_create_draft_pr_with_runner(
    runner: &impl CommandRunner,
    cwd: &Path,
    req: &GithubCreateDraftPrRequest,
) -> RpcResult<GithubCreateDraftPrResponse> {
    if !is_git_repo_with_runner(runner, cwd).await {
        return Err(
            RpcError::invalid("workspace is not a git repository").with_reason("not_git_repo")
        );
    }
    if req.draft == Some(false) {
        return Err(
            RpcError::forbidden("安全策略仅允许创建 Draft PR，禁止直接创建非草稿 PR")
                .with_reason("draft_only_policy"),
        );
    }
    if req.auto_merge == Some(true) {
        return Err(
            RpcError::forbidden("安全策略禁止自动合并 PR，合并必须由人工在 GitHub 完成")
                .with_reason("auto_merge_forbidden"),
        );
    }

    let source = validate_branch_name_with_runner(runner, cwd, &req.source_branch).await?;
    let target_raw = req
        .target_branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("main");
    let target = validate_branch_name_with_runner(runner, cwd, target_raw).await?;

    let title = req.title.trim();
    if title.is_empty() {
        return Err(RpcError::invalid("PR 标题 title 不能为空").with_reason("empty_pr_title"));
    }
    let body = req.body.as_deref().unwrap_or("");

    let (stdout, _) = run_gh_checked(
        runner,
        cwd,
        &[
            "pr", "create", "--draft", "--base", &target, "--head", &source, "--title", title,
            "--body", body,
        ],
        GH_DIFF_TIMEOUT_MS,
        "gh pr create",
        false,
    )
    .await?;

    let (url, number) = parse_pr_url_and_number(&stdout);
    Ok(GithubCreateDraftPrResponse {
        number,
        url,
        draft: true,
        source_branch: source,
        target_branch: target,
        title: title.to_string(),
        policy_note: "已创建 Draft PR（不自动合并，合并必须由人工在 GitHub 完成）".to_string(),
    })
}

async fn run_git_bytes_with_profile(
    cwd: &Path,
    args: &[&str],
    profile: GitCommandProfile,
    timeout_ms: u64,
) -> (i64, Vec<u8>, String) {
    let mut cmd = build_tokio_git_command(cwd, args, &[], profile);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    match tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), cmd.output()).await {
        Ok(Ok(out)) => (
            out.status.code().unwrap_or(-1) as i64,
            out.stdout,
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ),
        Ok(Err(e)) => (127, Vec::new(), e.to_string()),
        Err(_) => (-9, Vec::new(), "git command timed out".into()),
    }
}

async fn run_git_with_stdin_profile(
    cwd: &Path,
    args: &[&str],
    stdin_bytes: &[u8],
    profile: GitCommandProfile,
    timeout_ms: u64,
) -> (i64, String, String) {
    use tokio::io::AsyncWriteExt;

    let mut cmd = build_tokio_git_command(cwd, args, &[], profile);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (127, String::new(), e.to_string()),
    };
    if let Some(mut stdin) = child.stdin.take() {
        let payload = stdin_bytes.to_vec();
        let write_res = tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), async {
            stdin.write_all(&payload).await?;
            stdin.shutdown().await
        })
        .await;
        if let Err(_) | Ok(Err(_)) = write_res {
            let _ = child.kill().await;
            return (
                -9,
                String::new(),
                "failed writing patch to git stdin".into(),
            );
        }
    }
    match tokio::time::timeout(
        std::time::Duration::from_millis(timeout_ms),
        child.wait_with_output(),
    )
    .await
    {
        Ok(Ok(out)) => (
            out.status.code().unwrap_or(-1) as i64,
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ),
        Ok(Err(e)) => (127, String::new(), e.to_string()),
        Err(_) => (-9, String::new(), "git command timed out".into()),
    }
}

fn parse_porcelain_v1_z_entries(status_out: &str) -> (Vec<String>, Vec<String>) {
    let parts: Vec<&str> = status_out.split('\0').collect();
    let mut tracked = Vec::new();
    let mut untracked = Vec::new();
    let mut i = 0usize;
    while i < parts.len() {
        let entry = parts[i];
        i += 1;
        if entry.len() < 4 {
            continue;
        }
        let xy = &entry[..2];
        let path = entry[3..].to_string();
        let mut old_path = None;
        if (xy.starts_with('R') || xy.starts_with('C')) && i < parts.len() {
            old_path = Some(parts[i].to_string());
            i += 1;
        }
        if is_unsafe_relative_patch_path(&path) {
            continue;
        }
        if xy == "??" {
            untracked.push(path);
        } else {
            tracked.push(path);
            if let Some(op) = old_path
                && !is_unsafe_relative_patch_path(&op)
            {
                tracked.push(op);
            }
        }
    }
    tracked.sort();
    tracked.dedup();
    untracked.sort();
    untracked.dedup();
    (tracked, untracked)
}

fn is_unsafe_relative_patch_path(rel: &str) -> bool {
    let norm = rel.replace('\\', "/");
    norm.is_empty()
        || norm.starts_with('/')
        || norm.split('/').any(|s| s == ".." || s == ".git")
        || crate::drivers::has_sensitive_dir_component(Path::new(rel))
}

fn parse_apply_conflict_files(stderr: &str) -> Vec<String> {
    let mut files = Vec::new();
    for line in stderr.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("error: patch failed:") {
            let file = rest
                .trim()
                .rsplit_once(':')
                .map(|(p, _)| p)
                .unwrap_or(rest.trim())
                .trim();
            if !file.is_empty() {
                files.push(file.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("error: ")
            && let Some((file, _msg)) = rest.split_once(':')
        {
            let file = file.trim();
            if !file.is_empty() && !file.contains(' ') {
                files.push(file.to_string());
            }
        }
    }
    files.sort();
    files.dedup();
    files
}

fn parse_numstat_totals(numstat_out: &str) -> (i64, i64) {
    let mut additions = 0i64;
    let mut deletions = 0i64;
    for line in numstat_out.lines() {
        let mut cols = line.split('\t');
        let add = cols.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let del = cols.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        additions += add;
        deletions += del;
    }
    (additions, deletions)
}

/// Applies tracked modifications and untracked new files from an isolated task worktree
/// onto its base repository checkout after verifying base cleanliness and dry-run apply.
/// Leaves the task worktree intact.
pub async fn repo_apply_to_base_with_options(
    worktree_path: &Path,
    base_path: &Path,
    task_id: &str,
    trust: GitTrustOptions,
) -> RpcResult<RepoApplyToBaseResponse> {
    if !is_git_repo(worktree_path).await {
        return Err(RpcError::invalid("worktree path is not a git repository")
            .with_reason("not_a_git_repo"));
    }
    if !is_git_repo(base_path).await {
        return Err(
            RpcError::invalid("base checkout path is not a git repository")
                .with_reason("not_a_git_repo"),
        );
    }

    let wt_root = resolve_repo_root(worktree_path).await?;
    let base_root = resolve_repo_root(base_path).await?;
    let canon_wt = std::fs::canonicalize(&wt_root).unwrap_or(wt_root);
    let canon_base = std::fs::canonicalize(&base_root).unwrap_or(base_root);
    if canon_wt == canon_base {
        return Err(
            RpcError::invalid("task is not isolated in a separate worktree")
                .with_reason("not_worktree_task"),
        );
    }

    // 1. Preflight cleanliness check on base checkout.
    let (status_code, base_status_out, base_status_err) = run_git(
        &canon_base,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        20_000,
    )
    .await;
    if status_code != 0 {
        return Err(RpcError::new(
            "WORKSPACE_ERROR",
            format!(
                "git status on base checkout failed: {}",
                base_status_err.trim()
            ),
        ));
    }
    let (base_tracked_dirty, base_untracked_dirty) = parse_porcelain_v1_z_entries(&base_status_out);
    let mut dirty_files = Vec::with_capacity(base_tracked_dirty.len() + base_untracked_dirty.len());
    dirty_files.extend(base_tracked_dirty);
    dirty_files.extend(base_untracked_dirty);
    dirty_files.sort();
    dirty_files.dedup();
    if !dirty_files.is_empty() {
        let preview = dirty_files
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let suffix = if dirty_files.len() > 8 {
            format!(" (+{} more)", dirty_files.len() - 8)
        } else {
            String::new()
        };
        let mut err = RpcError::new(
            "DIRTY_BASE",
            format!(
                "Base checkout has uncommitted changes ({}{}). Commit or stash them before applying.",
                preview, suffix
            ),
        )
        .with_reason("dirty_base_checkout")
        .with_details(json!({
            "dirtyFiles": dirty_files,
            "basePath": canon_base.to_string_lossy(),
        }));
        err.http_status = 409;
        return Err(err);
    }

    // 2. Collect worktree tracked and untracked changes.
    let (wt_code, wt_status_out, wt_status_err) = run_git(
        &canon_wt,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        20_000,
    )
    .await;
    if wt_code != 0 {
        return Err(RpcError::new(
            "WORKSPACE_ERROR",
            format!("git status on worktree failed: {}", wt_status_err.trim()),
        ));
    }
    let (tracked_paths, untracked_paths) = parse_porcelain_v1_z_entries(&wt_status_out);
    if tracked_paths.is_empty() && untracked_paths.is_empty() {
        return Err(RpcError::invalid("worktree has no local changes to apply")
            .with_reason("no_worktree_changes"));
    }

    // 3. Preflight untracked file collisions and symlink safety before mutating anything.
    let mut untracked_conflicts = Vec::new();
    let mut untracked_additions = 0i64;
    for rel in &untracked_paths {
        let src = canon_wt.join(rel);
        let meta = std::fs::symlink_metadata(&src).map_err(|e| {
            RpcError::new(
                "WORKSPACE_ERROR",
                format!("failed to stat untracked file '{}': {}", rel, e),
            )
        })?;
        if meta.file_type().is_symlink() {
            let target_canon = std::fs::canonicalize(&src).map_err(|_| {
                RpcError::forbidden(format!("untracked symlink '{}' is invalid", rel))
                    .with_reason("symlink_escape")
            })?;
            if !target_canon.starts_with(&canon_wt) {
                return Err(RpcError::forbidden(format!(
                    "untracked symlink '{}' escapes worktree root",
                    rel
                ))
                .with_reason("symlink_escape"));
            }
        }
        let dst = canon_base.join(rel);
        if dst.exists() || std::fs::symlink_metadata(&dst).is_ok() {
            untracked_conflicts.push(rel.clone());
        } else if let Ok(bytes) = std::fs::read(&src) {
            untracked_additions += bytes.iter().filter(|&&b| b == b'\n').count() as i64
                + i64::from(!bytes.is_empty() && !bytes.ends_with(b"\n"));
        }
    }
    if !untracked_conflicts.is_empty() {
        let mut err = RpcError::new(
            "APPLY_CONFLICT",
            format!(
                "Cannot apply untracked files because they already exist in base checkout: {}",
                untracked_conflicts.join(", ")
            ),
        )
        .with_reason("patch_conflict")
        .with_details(json!({
            "conflictFiles": untracked_conflicts,
            "basePath": canon_base.to_string_lossy(),
        }));
        err.http_status = 409;
        return Err(err);
    }

    // 4. Generate tracked patch bundle and compute line stats.
    let apply_profile = GitCommandProfile::commit(trust.allow_hooks);
    let mut patch_bytes = Vec::new();
    let mut additions = untracked_additions;
    let mut deletions = 0i64;
    if !tracked_paths.is_empty() {
        let mut diff_args: Vec<&str> = Vec::with_capacity(7 + tracked_paths.len());
        diff_args.extend([
            "diff",
            "--binary",
            "--no-ext-diff",
            "--no-textconv",
            "HEAD",
            "--",
        ]);
        for p in &tracked_paths {
            diff_args.push(p.as_str());
        }
        let (dc, bytes, derr) = run_git_bytes_with_profile(
            &canon_wt,
            &diff_args,
            GitCommandProfile::read_only(),
            30_000,
        )
        .await;
        if dc != 0 {
            return Err(RpcError::new(
                "WORKSPACE_ERROR",
                format!("git diff on worktree failed: {}", derr.trim()),
            ));
        }
        patch_bytes = bytes;

        let mut stat_args: Vec<&str> = Vec::with_capacity(6 + tracked_paths.len());
        stat_args.extend(["diff", "--numstat", "--no-ext-diff", "HEAD", "--"]);
        for p in &tracked_paths {
            stat_args.push(p.as_str());
        }
        let (sc, stat_out, _) = run_git(&canon_wt, &stat_args, 20_000).await;
        if sc == 0 {
            let (ta, td) = parse_numstat_totals(&stat_out);
            additions += ta;
            deletions += td;
        }
    }

    // 5. Preflight dry-run via `git apply --check` before writing any files.
    if !patch_bytes.is_empty() {
        let (check_code, _out, check_err) = run_git_with_stdin_profile(
            &canon_base,
            &["apply", "--check", "--whitespace=nowarn", "-"],
            &patch_bytes,
            apply_profile,
            30_000,
        )
        .await;
        if check_code != 0 {
            let conflict_files = parse_apply_conflict_files(&check_err);
            let summary = if conflict_files.is_empty() {
                check_err.trim().to_string()
            } else {
                format!(
                    "Patch conflicts with base checkout in: {}",
                    conflict_files.join(", ")
                )
            };
            let mut err = RpcError::new("APPLY_CONFLICT", summary)
                .with_reason("patch_conflict")
                .with_details(json!({
                    "conflictFiles": conflict_files,
                    "stderr": check_err.trim(),
                    "basePath": canon_base.to_string_lossy(),
                }));
            err.http_status = 409;
            return Err(err);
        }
    }

    // 6. Apply tracked patch to base checkout.
    if !patch_bytes.is_empty() {
        let (apply_code, _out, apply_err) = run_git_with_stdin_profile(
            &canon_base,
            &["apply", "--whitespace=nowarn", "-"],
            &patch_bytes,
            apply_profile,
            30_000,
        )
        .await;
        if apply_code != 0 {
            let conflict_files = parse_apply_conflict_files(&apply_err);
            let mut err = RpcError::new(
                "APPLY_ERROR",
                format!("git apply failed: {}", apply_err.trim()),
            )
            .with_reason("patch_apply_failed")
            .with_details(json!({
                "conflictFiles": conflict_files,
                "stderr": apply_err.trim(),
            }));
            err.http_status = 409;
            return Err(err);
        }
    }

    // 7. Copy untracked new files into base checkout.
    for rel in &untracked_paths {
        let src = canon_wt.join(rel);
        let dst = canon_base.join(rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(internal_err)?;
        }
        std::fs::copy(&src, &dst).map_err(|e| {
            RpcError::new(
                "APPLY_ERROR",
                format!("failed to copy untracked file '{}': {}", rel, e),
            )
        })?;
    }

    let mut applied_files = Vec::with_capacity(tracked_paths.len() + untracked_paths.len());
    applied_files.extend(tracked_paths);
    applied_files.extend(untracked_paths.iter().cloned());
    applied_files.sort();
    applied_files.dedup();

    Ok(RepoApplyToBaseResponse {
        ok: true,
        task_id: task_id.to_string(),
        worktree_path: canon_wt.to_string_lossy().into_owned(),
        base_path: canon_base.to_string_lossy().into_owned(),
        applied_files,
        untracked_files: untracked_paths,
        additions,
        deletions,
        worktree_kept: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::tree_hash_of;

    async fn init_git_repo(dir: &Path) {
        let (c, _, e) = run_git(dir, &["init", "-q"], 10_000).await;
        assert_eq!(c, 0, "git init failed: {e}");
        let (c, _, _) = run_git(
            dir,
            &["config", "user.email", "test@workstation.local"],
            10_000,
        )
        .await;
        assert_eq!(c, 0);
        let (c, _, _) = run_git(dir, &["config", "user.name", "Test User"], 10_000).await;
        assert_eq!(c, 0);
    }

    #[tokio::test]
    async fn snapshot_and_restore_preserves_git_state_and_matches_tree_hash() {
        let work = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let repo = work.path();
        init_git_repo(repo).await;

        std::fs::write(repo.join(".gitignore"), "ignored_build/\n").unwrap();
        std::fs::write(repo.join("tracked.txt"), "v1\n").unwrap();
        std::fs::write(repo.join("to_delete.txt"), "keep me\n").unwrap();
        let (c, _, e) = run_git(
            repo,
            &["add", ".gitignore", "tracked.txt", "to_delete.txt"],
            10_000,
        )
        .await;
        assert_eq!(c, 0, "{e}");
        let (c, _, e) = run_git(repo, &["commit", "-q", "-m", "initial"], 10_000).await;
        assert_eq!(c, 0, "{e}");

        // Add an untracked file and ignored/build dirs before snapshot
        std::fs::write(repo.join("untracked_pre.txt"), "pre-turn untracked\n").unwrap();
        std::fs::create_dir_all(repo.join("ignored_build")).unwrap();
        std::fs::write(repo.join("ignored_build/cache.bin"), "build-cache").unwrap();
        std::fs::create_dir_all(repo.join("target")).unwrap();
        std::fs::write(repo.join("target/artifact.o"), "rust-artifact").unwrap();

        let (head_before, _, _) = run_git(repo, &["rev-parse", "HEAD"], 10_000).await;
        assert_eq!(head_before, 0);
        let (_, head_sha_before, _) = run_git(repo, &["rev-parse", "HEAD"], 10_000).await;
        let (_, status_before, _) = run_git(repo, &["status", "--porcelain=v1"], 10_000).await;
        let (_, branches_before, _) = run_git(repo, &["branch", "--list"], 10_000).await;
        let (_, stash_before, _) = run_git(repo, &["stash", "list"], 10_000).await;
        let (hash_before, _) = tree_hash_of(repo).await;

        // Capture shadow-tree snapshot
        let snap = create_checkpoint_snapshot(repo, home.path(), "task_1", "run_1")
            .await
            .expect("snapshot should succeed")
            .expect("git repo should produce snapshot");
        let (tree_oid, ref_name) = snap;
        assert_eq!(ref_name, "refs/workbench/checkpoints/task_1/run_1");

        // Verify snapshot did not alter treeHash, git status, HEAD, branches, or stash
        let (hash_after_snap, _) = tree_hash_of(repo).await;
        assert_eq!(hash_before, hash_after_snap);
        let (_, status_after_snap, _) = run_git(repo, &["status", "--porcelain=v1"], 10_000).await;
        assert_eq!(status_before, status_after_snap);
        let (_, head_sha_after_snap, _) = run_git(repo, &["rev-parse", "HEAD"], 10_000).await;
        assert_eq!(head_sha_before, head_sha_after_snap);
        let (_, branches_after_snap, _) = run_git(repo, &["branch", "--list"], 10_000).await;
        assert_eq!(branches_before, branches_after_snap);
        let (_, stash_after_snap, _) = run_git(repo, &["stash", "list"], 10_000).await;
        assert_eq!(stash_before, stash_after_snap);

        // Verify ref is pinned
        let (c, ref_oid, _) = run_git(repo, &["rev-parse", &ref_name], 10_000).await;
        assert_eq!(c, 0);
        assert_eq!(ref_oid.trim(), tree_oid);

        // Simulate agent turn making unwanted edits: modify, delete, create nested untracked file, update build cache
        std::fs::write(repo.join("tracked.txt"), "BROKEN v2\n").unwrap();
        std::fs::remove_file(repo.join("to_delete.txt")).unwrap();
        std::fs::write(repo.join("untracked_pre.txt"), "corrupted\n").unwrap();
        std::fs::create_dir_all(repo.join("src/extra")).unwrap();
        std::fs::write(repo.join("src/extra/new_file.rs"), "fn bad() {}\n").unwrap();
        std::fs::write(repo.join("ignored_build/cache.bin"), "build-cache-v2").unwrap();
        std::fs::write(repo.join("target/artifact.o"), "rust-artifact-v2").unwrap();

        let (hash_dirty, _) = tree_hash_of(repo).await;
        assert_ne!(hash_dirty, hash_before);

        // Restore to checkpoint
        let removed = restore_checkpoint_snapshot(repo, home.path(), "task_1", &tree_oid)
            .await
            .expect("restore should succeed");
        assert!(
            removed.iter().any(|p| p == "src/extra/new_file.rs"),
            "removed={removed:?}"
        );

        // Verify files & treeHash match snapshot exactly
        assert_eq!(
            std::fs::read_to_string(repo.join("tracked.txt")).unwrap(),
            "v1\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("to_delete.txt")).unwrap(),
            "keep me\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("untracked_pre.txt")).unwrap(),
            "pre-turn untracked\n"
        );
        assert!(!repo.join("src/extra/new_file.rs").exists());
        assert!(!repo.join("src/extra").exists());

        // Ignored & build directories must be preserved untouched
        assert_eq!(
            std::fs::read_to_string(repo.join("ignored_build/cache.bin")).unwrap(),
            "build-cache-v2"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("target/artifact.o")).unwrap(),
            "rust-artifact-v2"
        );

        let (hash_restored, _) = tree_hash_of(repo).await;
        assert_eq!(hash_restored, hash_before);

        // Real git index, HEAD, branches, and stash must still be untouched
        let (_, head_sha_after, _) = run_git(repo, &["rev-parse", "HEAD"], 10_000).await;
        assert_eq!(head_sha_before, head_sha_after);
        let (_, status_after, _) = run_git(repo, &["status", "--porcelain=v1"], 10_000).await;
        assert_eq!(status_before, status_after);

        // Delete ref & cleanup dir
        delete_checkpoint_ref(repo, &ref_name).await;
        let (c, _, _) = run_git(repo, &["rev-parse", "--verify", &ref_name], 10_000).await;
        assert_ne!(c, 0);
        cleanup_checkpoint_dir(home.path(), "task_1");
        assert!(!home.path().join("checkpoints/task_1").exists());
    }

    #[tokio::test]
    async fn non_git_workspace_returns_none_on_snapshot_and_rejects_restore() {
        let dir = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("hello.txt"), "world\n").unwrap();

        let snap = create_checkpoint_snapshot(dir.path(), home.path(), "task_ng", "run_1")
            .await
            .expect("non-git snapshot should return Ok(None)");
        assert!(snap.is_none());

        let err = restore_checkpoint_snapshot(dir.path(), home.path(), "task_ng", "deadbeef")
            .await
            .expect_err("non-git restore must fail");
        assert_eq!(err.code, "INVALID_INPUT");
        assert_eq!(err.reason_code.as_deref(), Some("not_git_repo"));
    }

    #[test]
    fn parse_remote_provider_handles_github_gitlab_and_sanitizes_credentials() {
        let (p, slug, clean) =
            parse_remote_provider("https://github.com/ToBeDefined/Workstation.git");
        assert_eq!(p, "github");
        assert_eq!(slug.as_deref(), Some("ToBeDefined/Workstation"));
        assert_eq!(clean, "https://github.com/ToBeDefined/Workstation.git");

        let (p, slug, clean) =
            parse_remote_provider("https://user:secret_tok@github.com/acme/demo.git");
        assert_eq!(p, "github");
        assert_eq!(slug.as_deref(), Some("acme/demo"));
        assert!(!clean.contains("secret_tok"));

        let (p, slug, _) = parse_remote_provider("git@github.com:org/repo.git");
        assert_eq!(p, "github");
        assert_eq!(slug.as_deref(), Some("org/repo"));

        let (p, slug, _) = parse_remote_provider("git@gitlab.company.internal:team/sub/app.git");
        assert_eq!(p, "gitlab");
        assert_eq!(slug.as_deref(), Some("team/sub/app"));

        let (p, slug, _) = parse_remote_provider("https://gitlab.com/group/project");
        assert_eq!(p, "gitlab");
        assert_eq!(slug.as_deref(), Some("group/project"));

        let (p, slug, _) = parse_remote_provider("/tmp/local-bare.git");
        assert_eq!(p, "unknown");
        assert_eq!(slug, None);
    }

    #[test]
    fn validate_branch_name_syntax_blocks_flag_injection_and_invalid_refs() {
        for ok in [
            "feat/local-git-pr",
            "workstation/task_123",
            "fix-issue-42",
            "release/v1.2.3",
        ] {
            assert!(
                validate_branch_name_syntax(ok).is_ok(),
                "expected valid branch name: {ok}"
            );
        }
        for bad in [
            "",
            "   ",
            "--force",
            "-f",
            "--exec=sh",
            "HEAD",
            "@",
            "feat..bad",
            "feat@{0}",
            "feat//bad",
            "/leading",
            "trailing/",
            ".hidden",
            "branch.lock",
            "has space",
            "bad~1",
            "bad^2",
            "bad:ref",
        ] {
            assert!(
                validate_branch_name_syntax(bad).is_err(),
                "expected invalid branch name to be rejected: {bad:?}"
            );
        }
    }

    #[test]
    fn parse_pr_url_and_number_extracts_github_pull_url() {
        let (url, num) = parse_pr_url_and_number(
            "Creating draft pull request...\nhttps://github.com/org/repo/pull/412\n",
        );
        assert_eq!(url, "https://github.com/org/repo/pull/412");
        assert_eq!(num, Some(412));
    }

    async fn seed_commit_for_checkpoint_tests(repo: &Path) -> String {
        init_git_repo(repo).await;
        std::fs::write(repo.join("file.txt"), "hello\n").unwrap();
        let (c, _, e) = run_git(repo, &["add", "file.txt"], 10_000).await;
        assert_eq!(c, 0, "{e}");
        let (c, _, e) = run_git(repo, &["commit", "-q", "-m", "init"], 10_000).await;
        assert_eq!(c, 0, "{e}");
        let (c, tree_oid, e) = run_git(repo, &["rev-parse", "HEAD^{tree}"], 10_000).await;
        assert_eq!(c, 0, "{e}");
        tree_oid.trim().to_string()
    }

    async fn create_refs_batch(repo: &Path, ref_names: &[String], oid: &str) {
        use tokio::io::AsyncWriteExt;

        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(repo)
            .args(["update-ref", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().expect("spawn git update-ref --stdin");
        let mut stdin = child.stdin.take().unwrap();
        let mut payload = String::new();
        for r in ref_names {
            payload.push_str(&format!("update {r} {oid}\n"));
        }
        stdin.write_all(payload.as_bytes()).await.unwrap();
        stdin.shutdown().await.unwrap();
        drop(stdin);
        let out = child.wait_with_output().await.unwrap();
        assert!(
            out.status.success(),
            "create_refs_batch failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn parse_porcelain_v2_status_handles_clean_attached_with_ab() {
        let out = concat!(
            "# branch.oid 0123456789abcdef0123456789abcdef01234567\0",
            "# branch.head feat/fast-branch-info\0",
            "# branch.upstream origin/feat/fast-branch-info\0",
            "# branch.ab +3 -2\0",
        );
        let parsed = parse_porcelain_v2_status(out);
        assert_eq!(
            parsed.oid.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert_eq!(parsed.branch.as_deref(), Some("feat/fast-branch-info"));
        assert!(!parsed.detached);
        assert_eq!(parsed.ahead_behind, Some((3, 2)));
        assert_eq!(parsed.dirty_count, 0);
        assert_eq!(parsed.staged_count, 0);
        assert_eq!(parsed.unstaged_count, 0);
    }

    #[test]
    fn parse_porcelain_v2_status_handles_detached_and_unborn_branches() {
        let detached_out = concat!(
            "# branch.oid deadbeef0123456789abcdef0123456789abcdef\0",
            "# branch.head (detached)\0",
        );
        let parsed = parse_porcelain_v2_status(detached_out);
        assert_eq!(parsed.branch, None);
        assert!(parsed.detached);
        assert_eq!(
            parsed.oid.as_deref(),
            Some("deadbeef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(parsed.ahead_behind, None);

        let unborn_out = concat!("# branch.oid (initial)\0", "# branch.head main\0",);
        let unborn = parse_porcelain_v2_status(unborn_out);
        assert_eq!(unborn.branch.as_deref(), Some("main"));
        assert!(!unborn.detached);
        assert_eq!(unborn.oid.as_deref(), Some("(initial)"));

        let initial_detached = concat!("# branch.oid (initial)\0", "# branch.head (detached)\0",);
        let init_det = parse_porcelain_v2_status(initial_detached);
        assert_eq!(init_det.branch, None);
        assert!(!init_det.detached);
    }

    #[test]
    fn parse_porcelain_v2_status_counts_staged_unstaged_untracked_renames_and_conflicts() {
        let out = concat!(
            "# branch.oid 0123456789abcdef0123456789abcdef01234567\0",
            "# branch.head main\0",
            // Staged only (M.)
            "1 M. N... 100644 100644 100644 aaaaaaa bbbbbbb staged.rs\0",
            // Unstaged only (.M)
            "1 .M N... 100644 100644 100644 aaaaaaa bbbbbbb unstaged.rs\0",
            // Both staged and unstaged (MM)
            "1 MM N... 100644 100644 100644 aaaaaaa bbbbbbb both.rs\0",
            // Rename (2 R.) with trailing NUL-separated origPath that must be skipped (even if named like an entry)
            "2 R. N... 100644 100644 100644 aaaaaaa bbbbbbb R100 new_name.rs\0? fake_orig_path.rs\0",
            // Unmerged conflict (u UU) -> staged + unstaged
            "u UU N... 100644 100644 100644 100644 aaaaaaa bbbbbbb ccccccc conflict.rs\0",
            // Untracked file (including 1-char filename)
            "? a\0",
            // Ignored file must not be counted
            "! ignored.log\0",
        );
        let parsed = parse_porcelain_v2_status(out);
        assert_eq!(parsed.dirty_count, 6);
        // Staged: staged.rs (M.), both.rs (MM), new_name.rs (R.), conflict.rs (UU) = 4
        assert_eq!(parsed.staged_count, 4);
        // Unstaged: unstaged.rs (.M), both.rs (MM), conflict.rs (UU), a (?) = 4
        assert_eq!(parsed.unstaged_count, 4);
    }

    #[test]
    fn resolve_default_target_branch_follows_exact_priority_order() {
        // 1. refs/remotes/<remote>/HEAD wins over everything
        let all_refs = concat!(
            "refs/heads/main\t\n",
            "refs/heads/master\t\n",
            "refs/remotes/origin/HEAD\torigin/develop\n",
            "refs/remotes/origin/main\t\n",
            "refs/remotes/origin/master\t\n",
        );
        assert_eq!(resolve_default_target_branch(all_refs, "origin"), "develop");

        // Slash in remote HEAD branch name
        let slash_head = "refs/remotes/upstream/HEAD\tupstream/release/v2\n";
        assert_eq!(
            resolve_default_target_branch(slash_head, "upstream"),
            "release/v2"
        );

        // 2. Local refs/heads/main beats master
        let local_main_and_master = "refs/heads/master\t\nrefs/heads/main\t\n";
        assert_eq!(
            resolve_default_target_branch(local_main_and_master, "origin"),
            "main"
        );

        // 3. Remote refs/remotes/<remote>/main beats local master
        let remote_main_and_local_master = "refs/heads/master\t\nrefs/remotes/origin/main\t\n";
        assert_eq!(
            resolve_default_target_branch(remote_main_and_local_master, "origin"),
            "main"
        );

        // 4. Local refs/heads/master beats remote master
        let local_master = "refs/heads/master\t\n";
        assert_eq!(
            resolve_default_target_branch(local_master, "origin"),
            "master"
        );

        // 5. Remote refs/remotes/<remote>/master
        let remote_master = "refs/remotes/origin/master\t\n";
        assert_eq!(
            resolve_default_target_branch(remote_master, "origin"),
            "master"
        );

        // 6. Fallback to "main" when no refs match
        assert_eq!(resolve_default_target_branch("", "origin"), "main");
        assert_eq!(
            resolve_default_target_branch("refs/remotes/other/master\t\n", "origin"),
            "main"
        );
    }

    #[test]
    fn parse_remote_v_prefers_origin_then_first_remote_and_handles_empty() {
        let with_origin_second = concat!(
            "alpha\thttps://github.com/org/alpha.git (fetch)\n",
            "alpha\thttps://github.com/org/alpha.git (push)\n",
            "origin\thttps://github.com/org/origin.git (fetch)\n",
            "origin\thttps://github.com/org/origin.git (push)\n",
        );
        assert_eq!(
            parse_remote_v(with_origin_second),
            (
                Some("origin".to_string()),
                Some("https://github.com/org/origin.git".to_string())
            )
        );

        let without_origin = concat!(
            "upstream\t/tmp/my repo/bare.git (fetch)\n",
            "upstream\t/tmp/my repo/bare.git (push)\n",
            "zeta\thttps://gitlab.com/org/zeta.git (fetch)\n",
        );
        assert_eq!(
            parse_remote_v(without_origin),
            (
                Some("upstream".to_string()),
                Some("/tmp/my repo/bare.git".to_string())
            )
        );

        assert_eq!(parse_remote_v(""), (None, None));
    }

    #[tokio::test]
    async fn repo_branch_info_subprocess_budget_regression_and_non_git_dir() {
        let tmp = tempfile::tempdir().unwrap();

        // 1. Non-git directory returns is_git_repo=false with exact defaults
        let non_git = tmp.path().join("plain_dir");
        std::fs::create_dir_all(&non_git).unwrap();
        let non_git_info = repo_branch_info(&non_git, Some("task-1")).await.unwrap();
        assert!(!non_git_info.is_git_repo);
        assert_eq!(non_git_info.branch, None);
        assert!(!non_git_info.detached);
        assert_eq!(non_git_info.default_target_branch, "main");
        assert_eq!(non_git_info.provider, "unknown");
        assert_eq!(non_git_info.suggested_branch, None);

        // 2. Setup bare remote + attached repo with upstream
        let bare = tmp.path().join("remote.git");
        std::fs::create_dir_all(&bare).unwrap();
        let (c, _, e) = run_git(&bare, &["init", "--bare", "-b", "main"], 10_000).await;
        assert_eq!(c, 0, "bare init failed: {e}");

        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo).await;
        let (c, _, _) = run_git(&repo, &["branch", "-M", "main"], 10_000).await;
        assert_eq!(c, 0);
        std::fs::write(repo.join("a.txt"), "v1\n").unwrap();
        let (c, _, _) = run_git(&repo, &["add", "a.txt"], 10_000).await;
        assert_eq!(c, 0);
        let (c, _, _) = run_git(&repo, &["commit", "-q", "-m", "init"], 10_000).await;
        assert_eq!(c, 0);
        let (c, _, _) = run_git(
            &repo,
            &["remote", "add", "origin", bare.to_str().unwrap()],
            10_000,
        )
        .await;
        assert_eq!(c, 0);
        let (c, _, _) = run_git(&repo, &["push", "-u", "origin", "main"], 10_000).await;
        assert_eq!(c, 0);

        // Add one local commit so ahead == 1
        std::fs::write(repo.join("a.txt"), "v2\n").unwrap();
        let (c, _, _) = run_git(&repo, &["commit", "-q", "-am", "second"], 10_000).await;
        assert_eq!(c, 0);

        // Attached branch with upstream MUST spawn at most 3 git subprocesses
        let (attached_info, attached_spawns) = TEST_GIT_SPAWN_COUNT
            .scope(std::sync::atomic::AtomicUsize::new(0), async {
                let info = repo_branch_info(&repo, None).await.unwrap();
                let n =
                    TEST_GIT_SPAWN_COUNT.with(|cnt| cnt.load(std::sync::atomic::Ordering::Relaxed));
                (info, n)
            })
            .await;
        assert!(
            attached_spawns <= 3,
            "attached branch with upstream spawned {attached_spawns} git subprocesses (budget: <= 3)"
        );
        assert!(attached_info.is_git_repo);
        assert_eq!(attached_info.branch.as_deref(), Some("main"));
        assert!(!attached_info.detached);
        assert_eq!(attached_info.ahead, 1);
        assert_eq!(attached_info.behind, 0);
        assert_eq!(attached_info.default_target_branch, "main");
        assert_eq!(attached_info.remote_name.as_deref(), Some("origin"));

        // 3. Detached worktree MUST spawn at most 4 git subprocesses
        let wt = tmp.path().join("wt_detached");
        let (c, _, e) = run_git(
            &repo,
            &["worktree", "add", "--detach", wt.to_str().unwrap(), "HEAD"],
            10_000,
        )
        .await;
        assert_eq!(c, 0, "worktree add failed: {e}");
        let (_, expected_sha, _) = run_git(&wt, &["rev-parse", "--short=7", "HEAD"], 10_000).await;

        let (detached_info, detached_spawns) = TEST_GIT_SPAWN_COUNT
            .scope(std::sync::atomic::AtomicUsize::new(0), async {
                let info = repo_branch_info(&wt, None).await.unwrap();
                let n =
                    TEST_GIT_SPAWN_COUNT.with(|cnt| cnt.load(std::sync::atomic::Ordering::Relaxed));
                (info, n)
            })
            .await;
        assert!(
            detached_spawns <= 4,
            "detached worktree spawned {detached_spawns} git subprocesses (budget: <= 4)"
        );
        assert!(detached_info.is_git_repo);
        assert_eq!(detached_info.branch, None);
        assert!(detached_info.detached);
        assert_eq!(detached_info.ahead, 1);
        assert_eq!(detached_info.behind, 0);
        assert_eq!(
            detached_info.suggested_branch.as_deref(),
            Some(format!("workstation/{}", expected_sha.trim()).as_str())
        );

        // Detached worktree with valid task_hint uses sanitized task_hint
        let hinted = repo_branch_info(&wt, Some("task_42")).await.unwrap();
        assert_eq!(
            hinted.suggested_branch.as_deref(),
            Some("workstation/task_42")
        );
    }

    #[tokio::test]
    async fn is_git_repo_detects_standard_nested_worktree_submodule_and_edge_cases() {
        let root_tmp = tempfile::tempdir().unwrap();
        let repo = root_tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo).await;
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        let (c, _, e) = run_git(&repo, &["add", "README.md"], 10_000).await;
        assert_eq!(c, 0, "{e}");
        let (c, _, e) = run_git(&repo, &["commit", "-q", "-m", "init"], 10_000).await;
        assert_eq!(c, 0, "{e}");

        // 1. Standard repository root
        assert!(is_git_repo(&repo).await);

        // 2. Nested subdirectory
        let nested = repo.join("a/b/c");
        std::fs::create_dir_all(&nested).unwrap();
        assert!(is_git_repo(&nested).await);

        // 3. Linked worktree created by create_worktree
        let wt_dir = root_tmp.path().join("linked-wt");
        create_worktree(&repo, &wt_dir)
            .await
            .expect("create_worktree should succeed");
        assert!(is_git_repo(&wt_dir).await);
        let wt_nested = wt_dir.join("sub/dir");
        std::fs::create_dir_all(&wt_nested).unwrap();
        assert!(is_git_repo(&wt_nested).await);

        // 4. Submodule-style relative gitdir: file
        let sub_dir = root_tmp.path().join("submodule-worktree");
        let sub_git_dir = root_tmp.path().join("modules/sub");
        std::fs::create_dir_all(&sub_dir).unwrap();
        std::fs::create_dir_all(&sub_git_dir).unwrap();
        std::fs::write(sub_git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(sub_dir.join(".git"), "gitdir: ../modules/sub\n").unwrap();
        assert!(is_git_repo(&sub_dir).await);
        let sub_nested = sub_dir.join("pkg/src");
        std::fs::create_dir_all(&sub_nested).unwrap();
        assert!(is_git_repo(&sub_nested).await);

        // 5. Paths inside a .git metadata directory must return false
        assert!(!is_git_repo(&repo.join(".git")).await);
        assert!(!is_git_repo(&repo.join(".git/objects")).await);

        // 6. Symlinked workspace paths
        #[cfg(unix)]
        {
            let link_to_repo = root_tmp.path().join("repo-symlink");
            std::os::unix::fs::symlink(&nested, &link_to_repo).unwrap();
            assert!(is_git_repo(&link_to_repo).await);

            let link_to_git_meta = root_tmp.path().join("git-meta-symlink");
            std::os::unix::fs::symlink(repo.join(".git"), &link_to_git_meta).unwrap();
            assert!(!is_git_repo(&link_to_git_meta).await);
        }

        // 7. Non-git directory
        let non_git = root_tmp.path().join("plain-dir");
        std::fs::create_dir_all(&non_git).unwrap();
        assert!(!is_git_repo(&non_git).await);

        // 8. Missing path and regular file path
        assert!(!is_git_repo(&root_tmp.path().join("does-not-exist")).await);
        assert!(!is_git_repo(&repo.join("README.md")).await);

        // 9. Empty .git directory (no HEAD file)
        let empty_dot_git_dir = root_tmp.path().join("empty-dot-git");
        std::fs::create_dir_all(empty_dot_git_dir.join(".git")).unwrap();
        assert!(!is_git_repo(&empty_dot_git_dir).await);

        // 10. Dangling .git file (points to non-existent target)
        let dangling_dir = root_tmp.path().join("dangling-gitfile");
        std::fs::create_dir_all(&dangling_dir).unwrap();
        std::fs::write(dangling_dir.join(".git"), "gitdir: ../nonexistent/gitdir\n").unwrap();
        assert!(!is_git_repo(&dangling_dir).await);

        // 11. Malformed .git files (missing prefix, empty target, invalid UTF-8)
        let bad_prefix_dir = root_tmp.path().join("bad-prefix-gitfile");
        std::fs::create_dir_all(&bad_prefix_dir).unwrap();
        std::fs::write(bad_prefix_dir.join(".git"), "not-a-gitdir-pointer\n").unwrap();
        assert!(!is_git_repo(&bad_prefix_dir).await);

        let empty_target_dir = root_tmp.path().join("empty-target-gitfile");
        std::fs::create_dir_all(&empty_target_dir).unwrap();
        std::fs::write(empty_target_dir.join(".git"), "gitdir:   \n").unwrap();
        assert!(!is_git_repo(&empty_target_dir).await);

        let binary_gitfile_dir = root_tmp.path().join("binary-gitfile");
        std::fs::create_dir_all(&binary_gitfile_dir).unwrap();
        std::fs::write(binary_gitfile_dir.join(".git"), [0xff, 0xfe, 0x00, 0x80]).unwrap();
        assert!(!is_git_repo(&binary_gitfile_dir).await);
    }

    #[tokio::test]
    async fn is_git_repo_and_build_mission_latency_improves_over_subprocess() {
        use crate::auth::AuthManager;
        use crate::db::Db;
        use crate::gitlab::GitlabClient;
        use crate::hub::Hub;
        use crate::read_model::build_mission;
        use crate::store::Store;
        use crate::supervisor::Supervisor;
        use crate::{AppState, ServerConfig};
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("bench-repo");
        std::fs::create_dir_all(&repo).unwrap();
        init_git_repo(&repo).await;
        let nested = repo.join("src/nested");
        std::fs::create_dir_all(&nested).unwrap();

        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let db = Db::open(&home.join("bench.db")).await.unwrap();
        let hub = Arc::new(Hub::new());
        let store = Store::new(db, hub.clone());
        let auth = AuthManager::load_or_init(store.clone(), &home);
        let supervisor = Arc::new(Supervisor::new(home.clone(), None));
        let cfg = ServerConfig {
            home: home.clone(),
            socket_path: home.join("workstation.sock"),
            ..Default::default()
        };
        let (shutdown_tx, _) = tokio::sync::watch::channel(false);
        let workspace_roots_cache = crate::workspace::WorkspaceRootsCache::new(&cfg);
        let state = Arc::new_cyclic(|weak| AppState {
            config: cfg,
            app_runtime: Arc::new(crate::app_runtime::AppRuntime::new(
                weak.clone(),
                store.clone(),
                hub.clone(),
            )),
            store: store.clone(),
            hub,
            supervisor,
            gitlab: GitlabClient::from_env(),
            auth,
            workspace_roots_cache,
            started_at: now_ms(),
            shutdown_tx,
        });

        let req: LaunchRequest = serde_json::from_value(json!({
            "goal": "latency benchmark task",
            "cwd": nested.to_string_lossy().to_string(),
        }))
        .unwrap();
        let (task, _) = store.create_task(&req, "autonomy").await.unwrap();

        const ITERS: usize = 50;
        // Warm up blocking thread pool and SQLite read pool.
        assert!(is_git_repo(&nested).await);
        let _ = build_mission(&state, &task.id, true).await.unwrap();

        let mut subprocess_samples = Vec::with_capacity(ITERS);
        for _ in 0..ITERS {
            let t0 = Instant::now();
            let (code, _, _) =
                run_git(&nested, &["rev-parse", "--is-inside-work-tree"], 10_000).await;
            assert_eq!(code, 0);
            subprocess_samples.push(t0.elapsed());
        }

        let mut sync_in_process_samples = Vec::with_capacity(ITERS);
        for _ in 0..ITERS {
            let t0 = Instant::now();
            assert!(is_git_repo_in_process(&nested));
            sync_in_process_samples.push(t0.elapsed());
        }

        let mut in_process_samples = Vec::with_capacity(ITERS);
        for _ in 0..ITERS {
            let t0 = Instant::now();
            assert!(is_git_repo(&nested).await);
            in_process_samples.push(t0.elapsed());
        }

        let mut mission_samples = Vec::with_capacity(ITERS);
        for _ in 0..ITERS {
            let t0 = Instant::now();
            let mission = build_mission(&state, &task.id, true).await.unwrap();
            assert_eq!(mission["isGitRepo"], json!(true));
            mission_samples.push(t0.elapsed());
        }

        subprocess_samples.sort_unstable();
        sync_in_process_samples.sort_unstable();
        in_process_samples.sort_unstable();
        mission_samples.sort_unstable();

        let sub_med = subprocess_samples[ITERS / 2];
        let sync_med = sync_in_process_samples[ITERS / 2];
        let inproc_med = in_process_samples[ITERS / 2];
        let mission_med = mission_samples[ITERS / 2];

        eprintln!(
            "is_git_repo 50-iter median: subprocess={:.3}ms, sync_in_process={:.4}ms, async_is_git_repo={:.4}ms, build_mission={:.3}ms",
            sub_med.as_secs_f64() * 1000.0,
            sync_med.as_secs_f64() * 1000.0,
            inproc_med.as_secs_f64() * 1000.0,
            mission_med.as_secs_f64() * 1000.0,
        );

        assert!(
            sync_med < Duration::from_micros(500),
            "expected in-process git discovery median < 0.5ms, got {:?}",
            sync_med
        );
        assert!(
            inproc_med < Duration::from_millis(2) && inproc_med * 2 < sub_med,
            "expected async is_git_repo ({:?}) to be < 2ms and >2x faster than subprocess ({:?})",
            inproc_med,
            sub_med
        );
        // Note: `build_mission` executes instrumented SQLite + read-model JSON work in addition
        // to `is_git_repo`, whereas `run_git` invokes an uninstrumented external `git` binary.
        // Under `cargo-llvm-cov` or CI load, racing `mission_med` against `sub_med` is brittle,
        // so we assert `build_mission` correctness above and log `mission_med` for diagnostics.
    }

    #[tokio::test]
    async fn repo_diff_non_git_directory_returns_empty_summary() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("plain.txt"), "hello\n").unwrap();

        let (files, patch, summary) = repo_diff(dir.path()).await.unwrap();
        assert!(files.is_empty());
        assert!(patch.is_empty());
        assert_eq!(summary["isGitRepo"], json!(false));
        assert_eq!(summary["files"], json!(0));
        assert_eq!(summary["cwd"], json!(dir.path()));
    }

    #[tokio::test]
    async fn repo_diff_covers_modified_added_deleted_renamed_and_untracked_files() {
        let work = tempfile::tempdir().unwrap();
        let repo = work.path();
        init_git_repo(repo).await;

        std::fs::write(repo.join("mod.txt"), "a\nb\n").unwrap();
        std::fs::write(repo.join("del.txt"), "bye\n").unwrap();
        std::fs::write(repo.join("old_name.txt"), "keep\nline2\n").unwrap();
        let (c, _, e) = run_git(repo, &["add", "."], 10_000).await;
        assert_eq!(c, 0, "{e}");
        let (c, _, e) = run_git(repo, &["commit", "-q", "-m", "initial"], 10_000).await;
        assert_eq!(c, 0, "{e}");

        std::fs::write(repo.join("mod.txt"), "a\nb2\nc\n").unwrap();
        std::fs::remove_file(repo.join("del.txt")).unwrap();
        let (c, _, e) = run_git(repo, &["mv", "old_name.txt", "new_name.txt"], 10_000).await;
        assert_eq!(c, 0, "{e}");
        std::fs::write(repo.join("staged_add.txt"), "staged\n").unwrap();
        let (c, _, e) = run_git(repo, &["add", "staged_add.txt"], 10_000).await;
        assert_eq!(c, 0, "{e}");
        std::fs::write(repo.join("untracked.txt"), "fresh1\nfresh2\n").unwrap();

        let (files, patch, summary) = repo_diff(repo).await.unwrap();
        assert_eq!(summary["isGitRepo"], json!(true));
        assert_eq!(summary["files"], json!(5));
        assert_eq!(summary["truncated"], json!(false));
        assert_eq!(files.len(), 5);

        let mod_f = files.iter().find(|f| f.path == "mod.txt").unwrap();
        assert_eq!(mod_f.status, "modified");
        assert_eq!(mod_f.old_content, "a\nb\n");
        assert_eq!(mod_f.new_content, "a\nb2\nc\n");
        assert_eq!(mod_f.additions, 2);
        assert_eq!(mod_f.deletions, 1);

        let del_f = files.iter().find(|f| f.path == "del.txt").unwrap();
        assert_eq!(del_f.status, "deleted");
        assert_eq!(del_f.old_content, "bye\n");
        assert_eq!(del_f.new_content, "");
        assert_eq!(del_f.deletions, 1);

        let ren_f = files.iter().find(|f| f.path == "new_name.txt").unwrap();
        assert_eq!(ren_f.status, "renamed");
        assert_eq!(ren_f.old_path.as_deref(), Some("old_name.txt"));
        assert_eq!(ren_f.old_content, "keep\nline2\n");
        assert_eq!(ren_f.new_content, "keep\nline2\n");

        let add_f = files.iter().find(|f| f.path == "staged_add.txt").unwrap();
        assert_eq!(add_f.status, "added");
        assert!(add_f.staged);
        assert_eq!(add_f.old_content, "");
        assert_eq!(add_f.new_content, "staged\n");
        assert_eq!(add_f.additions, 1);

        let untracked_f = files.iter().find(|f| f.path == "untracked.txt").unwrap();
        assert_eq!(untracked_f.status, "added");
        assert!(!untracked_f.staged);
        assert!(untracked_f.unstaged);
        assert_eq!(untracked_f.old_content, "");
        assert_eq!(untracked_f.new_content, "fresh1\nfresh2\n");
        assert_eq!(untracked_f.additions, 2);

        assert!(patch.contains("mod.txt"));
        assert!(patch.contains("del.txt"));
        assert!(patch.contains("staged_add.txt"));
        assert!(patch.contains("--- /dev/null\n+++ b/untracked.txt\n"));
    }

    #[tokio::test]
    async fn repo_diff_unborn_head_staged_diff() {
        let work = tempfile::tempdir().unwrap();
        let repo = work.path();
        init_git_repo(repo).await;

        std::fs::write(repo.join("first_staged.txt"), "staged line\n").unwrap();
        let (c, _, e) = run_git(repo, &["add", "first_staged.txt"], 10_000).await;
        assert_eq!(c, 0, "{e}");

        let (files, patch, summary) = repo_diff(repo).await.unwrap();
        assert_eq!(summary["isGitRepo"], json!(true));
        assert_eq!(summary["files"], json!(1));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "first_staged.txt");
        assert_eq!(files[0].status, "added");
        assert!(files[0].staged);
        assert_eq!(files[0].old_content, "");
        assert_eq!(files[0].new_content, "staged line\n");
        assert_eq!(files[0].additions, 1);
        assert!(patch.contains("first_staged.txt"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn repo_diff_skips_escaping_symlinks_and_sensitive_components() {
        use std::os::unix::fs::symlink;

        let work = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let repo = work.path();
        init_git_repo(repo).await;

        std::fs::write(repo.join("base.txt"), "init\n").unwrap();
        let (c, _, e) = run_git(repo, &["add", "base.txt"], 10_000).await;
        assert_eq!(c, 0, "{e}");
        let (c, _, e) = run_git(repo, &["commit", "-q", "-m", "init"], 10_000).await;
        assert_eq!(c, 0, "{e}");

        // Outside-root symlink must yield empty new_content.
        let secret_outside = outside.path().join("outside_secret.txt");
        std::fs::write(&secret_outside, "TOP SECRET OUTSIDE\n").unwrap();
        symlink(&secret_outside, repo.join("escape_link.txt")).unwrap();

        // Direct sensitive directory file must be excluded from entries.
        std::fs::create_dir_all(repo.join(".ssh")).unwrap();
        std::fs::write(repo.join(".ssh/id_rsa"), "PRIVATE KEY\n").unwrap();

        // Symlink with benign name pointing into a sensitive directory must yield empty new_content.
        symlink(repo.join(".ssh/id_rsa"), repo.join("benign_link.txt")).unwrap();

        let (files, _patch, _summary) = repo_diff(repo).await.unwrap();
        assert!(
            !files.iter().any(|f| f.path.contains(".ssh")),
            "sensitive paths must be excluded: {:?}",
            files.iter().map(|f| &f.path).collect::<Vec<_>>()
        );

        let escape_entry = files
            .iter()
            .find(|f| f.path == "escape_link.txt")
            .expect("escape_link.txt entry present");
        assert_eq!(escape_entry.new_content, "");

        let benign_link_entry = files
            .iter()
            .find(|f| f.path == "benign_link.txt")
            .expect("benign_link.txt entry present");
        assert_eq!(benign_link_entry.new_content, "");
    }

    #[tokio::test]
    async fn repo_diff_truncates_oversized_files_on_utf8_boundary() {
        let work = tempfile::tempdir().unwrap();
        let repo = work.path();
        init_git_repo(repo).await;

        std::fs::write(repo.join("seed.txt"), "seed\n").unwrap();
        let (c, _, e) = run_git(repo, &["add", "seed.txt"], 10_000).await;
        assert_eq!(c, 0, "{e}");
        let (c, _, e) = run_git(repo, &["commit", "-q", "-m", "init"], 10_000).await;
        assert_eq!(c, 0, "{e}");

        // Build >1 MiB content with a 3-byte UTF-8 character straddling MAX_DIFF_FILE_BYTES.
        let mut oversized = "a".repeat(MAX_DIFF_FILE_BYTES - 1);
        oversized.push_str("中extra_tail_bytes\n");
        std::fs::write(repo.join("oversized.txt"), &oversized).unwrap();

        let (files, _patch, _summary) = repo_diff(repo).await.unwrap();
        let entry = files
            .iter()
            .find(|f| f.path == "oversized.txt")
            .expect("oversized.txt present");
        assert_eq!(entry.new_content.len(), MAX_DIFF_FILE_BYTES - 1);
        assert!(!entry.new_content.contains('\u{FFFD}'));
    }

    #[test]
    fn repo_diff_regression_no_per_file_tokio_fs_and_no_runtime_starvation() {
        // Guard against reintroducing per-file tokio::fs calls in repo_diff.
        let src = include_str!("gitops.rs");
        let start = src
            .find("pub async fn repo_diff(")
            .expect("repo_diff function present");
        let end = src[start..]
            .find("\nfn format_untracked_patch(")
            .expect("format_untracked_patch follows repo_diff");
        let repo_diff_body = &src[start..start + end];
        assert!(
            !repo_diff_body.contains("tokio::fs::"),
            "repo_diff must not use per-file tokio::fs calls"
        );
        assert!(
            !repo_diff_body.contains("read_capped_async"),
            "repo_diff must use synchronous read_capped_sync inside spawn_blocking"
        );

        // Verify a single-threaded Tokio runtime stays responsive during a large multi-file diff.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let work = tempfile::tempdir().unwrap();
            let repo = work.path();
            init_git_repo(repo).await;

            for i in 0..50 {
                let content: String = (0..250)
                    .map(|j| format!("file_{i:02} line_{j:03} baseline payload\n"))
                    .collect();
                std::fs::write(repo.join(format!("f_{i:02}.txt")), content).unwrap();
            }
            let (c, _, e) = run_git(repo, &["add", "."], 10_000).await;
            assert_eq!(c, 0, "{e}");
            let (c, _, e) = run_git(repo, &["commit", "-q", "-m", "seed"], 10_000).await;
            assert_eq!(c, 0, "{e}");

            for i in 0..50 {
                let content: String = (0..250)
                    .map(|j| format!("file_{i:02} line_{j:03} modified_{j} payload\n"))
                    .collect();
                std::fs::write(repo.join(format!("f_{i:02}.txt")), content).unwrap();
            }

            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stop_c = stop.clone();
            let ticks = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let ticks_c = ticks.clone();
            let max_gap_ms = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let gap_c = max_gap_ms.clone();

            let ticker = tokio::spawn(async move {
                let mut last = std::time::Instant::now();
                while !stop_c.load(std::sync::atomic::Ordering::Relaxed) {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    let now = std::time::Instant::now();
                    let gap = now.duration_since(last).as_millis() as u64;
                    gap_c.fetch_max(gap, std::sync::atomic::Ordering::Relaxed);
                    ticks_c.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    last = now;
                }
            });

            let (files, _patch, summary) = repo_diff(repo).await.unwrap();
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = ticker.await;

            assert_eq!(files.len(), 50);
            assert_eq!(summary["files"], json!(50));
            assert!(
                ticks.load(std::sync::atomic::Ordering::Relaxed) >= 1,
                "concurrent async timer task should make progress during repo_diff"
            );
            let worst_gap = max_gap_ms.load(std::sync::atomic::Ordering::Relaxed);
            assert!(
                worst_gap < 250,
                "single-threaded Tokio runtime stalled for {worst_gap}ms during repo_diff"
            );
        });
    }

    #[derive(Default)]
    struct FakeCommandRunner {
        git_responses:
            std::sync::Mutex<std::collections::HashMap<Vec<String>, (i64, String, String)>>,
        gh_outcomes: std::sync::Mutex<std::collections::VecDeque<GhCommandOutcome>>,
        git_calls: std::sync::Mutex<Vec<Vec<String>>>,
        gh_calls: std::sync::Mutex<Vec<Vec<String>>>,
    }

    impl FakeCommandRunner {
        fn new() -> Self {
            Self::default()
        }

        fn git_repo() -> Self {
            Self::new().with_git(&["rev-parse", "--is-inside-work-tree"], 0, "true\n", "")
        }

        fn with_git(self, args: &[&str], code: i64, stdout: &str, stderr: &str) -> Self {
            self.git_responses.lock().unwrap().insert(
                args.iter().map(|s| (*s).to_string()).collect(),
                (code, stdout.to_string(), stderr.to_string()),
            );
            self
        }

        fn with_gh(self, outcome: GhCommandOutcome) -> Self {
            self.gh_outcomes.lock().unwrap().push_back(outcome);
            self
        }

        fn git_calls(&self) -> Vec<Vec<String>> {
            self.git_calls.lock().unwrap().clone()
        }

        fn gh_calls(&self) -> Vec<Vec<String>> {
            self.gh_calls.lock().unwrap().clone()
        }
    }

    impl CommandRunner for FakeCommandRunner {
        async fn run_git_with_profile(
            &self,
            _cwd: &Path,
            args: &[&str],
            _envs: &[(&str, &str)],
            _profile: GitCommandProfile,
            _timeout_ms: u64,
        ) -> (i64, String, String) {
            let key: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
            self.git_calls.lock().unwrap().push(key.clone());
            self.git_responses
                .lock()
                .unwrap()
                .get(&key)
                .cloned()
                .unwrap_or_else(|| (1, String::new(), format!("unmocked git args: {key:?}")))
        }

        async fn run_gh(&self, _cwd: &Path, args: &[&str], _timeout_ms: u64) -> GhCommandOutcome {
            let key: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
            self.gh_calls.lock().unwrap().push(key);
            self.gh_outcomes
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(GhCommandOutcome::NotFound)
        }
    }

    #[tokio::test]
    async fn fake_runner_repo_branch_info_handles_non_git_directory() {
        let runner = FakeCommandRunner::new().with_git(
            &["rev-parse", "--is-inside-work-tree"],
            128,
            "",
            "fatal: not a git repository",
        );
        let info = repo_branch_info_with_runner(&runner, Path::new("/virtual/non-git"), None)
            .await
            .expect("non-git should return Ok");
        assert!(!info.is_git_repo);
        assert_eq!(info.branch, None);
        assert!(!info.detached);
        assert_eq!(info.default_target_branch, "main");
        assert_eq!(info.provider, "unknown");
        assert_eq!(info.suggested_branch, None);
        assert_eq!(runner.git_calls().len(), 4);
    }

    #[tokio::test]
    async fn fake_runner_repo_branch_info_handles_normal_branch_and_remote() {
        let status_v2 = concat!(
            "# branch.oid 0123456789abcdef0123456789abcdef01234567\0",
            "# branch.head feat/runner-seam\0",
            "# branch.upstream origin/feat/runner-seam\0",
            "# branch.ab +3 -1\0",
            "1 M. N... 100644 100644 100644 aaaaaaa bbbbbbb src/a.rs\0",
            "1 .M N... 100644 100644 100644 aaaaaaa bbbbbbb src/b.rs\0",
            "? src/c.rs\0",
        );
        let runner = FakeCommandRunner::new()
            .with_git(
                &[
                    "status",
                    "--porcelain=v2",
                    "--branch",
                    "-z",
                    "--untracked-files=all",
                ],
                0,
                status_v2,
                "",
            )
            .with_git(
                &["remote", "-v"],
                0,
                "origin\thttps://github.com/ToBeDefined/Workstation.git (fetch)\norigin\thttps://github.com/ToBeDefined/Workstation.git (push)\n",
                "",
            )
            .with_git(
                &[
                    "for-each-ref",
                    "--format=%(refname)%09%(symref:short)",
                    "refs/heads/main",
                    "refs/heads/master",
                    "refs/remotes/*/HEAD",
                    "refs/remotes/*/main",
                    "refs/remotes/*/master",
                ],
                0,
                "refs/remotes/origin/HEAD\torigin/main\n",
                "",
            );

        let info = repo_branch_info_with_runner(&runner, Path::new("/virtual/repo"), None)
            .await
            .expect("branch info should succeed");
        assert!(info.is_git_repo);
        assert_eq!(info.branch.as_deref(), Some("feat/runner-seam"));
        assert!(!info.detached);
        assert_eq!(info.default_target_branch, "main");
        assert_eq!(info.dirty_count, 3);
        assert_eq!(info.staged_count, 1);
        assert_eq!(info.unstaged_count, 2);
        assert_eq!(info.ahead, 3);
        assert_eq!(info.behind, 1);
        assert_eq!(info.remote_name.as_deref(), Some("origin"));
        assert_eq!(info.provider, "github");
        assert_eq!(info.repo_slug.as_deref(), Some("ToBeDefined/Workstation"));
        assert_eq!(info.suggested_branch.as_deref(), Some("feat/runner-seam"));
        assert_eq!(runner.git_calls().len(), 3);
    }

    #[tokio::test]
    async fn fake_runner_repo_branch_info_handles_detached_head_and_task_hint() {
        let status_v2 = concat!(
            "# branch.oid abc1234567890abcdef0123456789abcdef01234\0",
            "# branch.head (detached)\0",
        );
        let runner = FakeCommandRunner::new()
            .with_git(
                &[
                    "status",
                    "--porcelain=v2",
                    "--branch",
                    "-z",
                    "--untracked-files=all",
                ],
                0,
                status_v2,
                "",
            )
            .with_git(&["remote", "-v"], 0, "", "")
            .with_git(
                &[
                    "for-each-ref",
                    "--format=%(refname)%09%(symref:short)",
                    "refs/heads/main",
                    "refs/heads/master",
                    "refs/remotes/*/HEAD",
                    "refs/remotes/*/main",
                    "refs/remotes/*/master",
                ],
                0,
                "refs/heads/master\t\n",
                "",
            );

        let info_with_hint = repo_branch_info_with_runner(
            &runner,
            Path::new("/virtual/detached"),
            Some("task/42 fix"),
        )
        .await
        .expect("detached branch info with hint should succeed");
        assert!(info_with_hint.is_git_repo);
        assert!(info_with_hint.detached);
        assert_eq!(info_with_hint.branch, None);
        assert_eq!(info_with_hint.default_target_branch, "master");
        assert_eq!(
            info_with_hint.suggested_branch.as_deref(),
            Some("workstation/task_42_fix")
        );

        let info_without_hint =
            repo_branch_info_with_runner(&runner, Path::new("/virtual/detached"), None)
                .await
                .expect("detached branch info without hint should succeed");
        assert_eq!(
            info_without_hint.suggested_branch.as_deref(),
            Some("workstation/abc1234")
        );
    }

    #[tokio::test]
    async fn delete_checkpoint_refs_removes_50_refs_in_batch() {
        let work = tempfile::tempdir().unwrap();
        let repo = work.path();
        let tree_oid = seed_commit_for_checkpoint_tests(repo).await;

        let ref_names: Vec<String> = (0..50)
            .map(|i| checkpoint_ref_name("task_batch", &format!("run_{i:03}")))
            .collect();
        create_refs_batch(repo, &ref_names, &tree_oid).await;

        for r in &ref_names {
            let (c, _, _) = run_git(repo, &["rev-parse", "--verify", r], 10_000).await;
            assert_eq!(c, 0, "expected ref {r} to exist before deletion");
        }

        let ref_slices: Vec<&str> = ref_names.iter().map(String::as_str).collect();
        delete_checkpoint_refs(repo, &ref_slices).await;

        for r in &ref_names {
            let (c, _, _) = run_git(repo, &["rev-parse", "--verify", r], 10_000).await;
            assert_ne!(c, 0, "expected ref {r} to be deleted");
        }
    }

    #[tokio::test]
    async fn delete_checkpoint_refs_handles_missing_empty_and_duplicate_refs() {
        let work = tempfile::tempdir().unwrap();
        let repo = work.path();
        let tree_oid = seed_commit_for_checkpoint_tests(repo).await;

        let existing: Vec<String> = (0..5)
            .map(|i| checkpoint_ref_name("task_mix", &format!("run_{i}")))
            .collect();
        create_refs_batch(repo, &existing, &tree_oid).await;

        let missing_a = checkpoint_ref_name("task_mix", "missing_a");
        let missing_b = checkpoint_ref_name("task_mix", "missing_b");
        let input: Vec<&str> = vec![
            "",
            existing[0].as_str(),
            existing[0].as_str(),
            missing_a.as_str(),
            existing[1].as_str(),
            "",
            existing[2].as_str(),
            existing[2].as_str(),
            missing_b.as_str(),
            existing[3].as_str(),
            existing[4].as_str(),
        ];

        delete_checkpoint_refs(repo, &input).await;

        for r in &existing {
            let (c, _, _) = run_git(repo, &["rev-parse", "--verify", r], 10_000).await;
            assert_ne!(c, 0, "expected existing ref {r} to be deleted");
        }
    }

    #[tokio::test]
    async fn delete_checkpoint_refs_handles_non_git_dir_and_empty_list() {
        let dir = tempfile::tempdir().unwrap();
        let some_ref = checkpoint_ref_name("task_ng", "run_1");

        // Non-Git directory returns cleanly without error
        delete_checkpoint_refs(dir.path(), &[some_ref.as_str()]).await;

        // Empty and all-empty ref lists return cleanly without invoking Git
        let missing_dir = dir.path().join("does_not_exist");
        delete_checkpoint_refs(&missing_dir, &[]).await;
        delete_checkpoint_refs(&missing_dir, &["", ""]).await;
    }

    #[tokio::test]
    async fn delete_checkpoint_refs_falls_back_per_ref_on_batch_failure() {
        let work = tempfile::tempdir().unwrap();
        let repo = work.path();
        let tree_oid = seed_commit_for_checkpoint_tests(repo).await;

        let valid_refs: Vec<String> = (0..5)
            .map(|i| checkpoint_ref_name("task_fallback", &format!("run_{i}")))
            .collect();
        create_refs_batch(repo, &valid_refs, &tree_oid).await;

        // Mix an invalid ref name ("..") that causes `git update-ref --stdin` to fail the batch
        let mixed: Vec<&str> = vec![
            valid_refs[0].as_str(),
            valid_refs[1].as_str(),
            "refs/workbench/checkpoints/task_fallback/bad..ref",
            valid_refs[2].as_str(),
            valid_refs[3].as_str(),
            valid_refs[4].as_str(),
        ];

        delete_checkpoint_refs(repo, &mixed).await;

        for r in &valid_refs {
            let (c, _, _) = run_git(repo, &["rev-parse", "--verify", r], 10_000).await;
            assert_ne!(
                c, 0,
                "expected valid ref {r} to be deleted via per-ref fallback"
            );
        }
    }

    #[tokio::test]
    async fn fake_runner_repo_commit_rejects_non_git_empty_message_and_detached_head() {
        let non_git = FakeCommandRunner::new().with_git(
            &["rev-parse", "--is-inside-work-tree"],
            128,
            "",
            "not a git repo",
        );
        let base_req = RepoCommitRequest {
            cwd: Some("/virtual/repo".into()),
            repo_path: None,
            task_id: None,
            message: "feat: test".into(),
            branch: None,
            stage_all: Some(true),
            paths: vec![],
        };
        let err = repo_commit_with_runner(&non_git, Path::new("/virtual/repo"), &base_req)
            .await
            .expect_err("non-git commit must fail");
        assert_eq!(err.code, "INVALID_INPUT");
        assert_eq!(err.reason_code.as_deref(), Some("not_git_repo"));

        let empty_msg_req = RepoCommitRequest {
            message: "   ".into(),
            ..base_req.clone()
        };
        let err = repo_commit_with_runner(
            &FakeCommandRunner::git_repo(),
            Path::new("/virtual/repo"),
            &empty_msg_req,
        )
        .await
        .expect_err("empty message must fail");
        assert_eq!(err.code, "INVALID_INPUT");
        assert_eq!(err.reason_code.as_deref(), Some("empty_commit_message"));

        let detached = FakeCommandRunner::git_repo().with_git(
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            1,
            "",
            "",
        );
        let err = repo_commit_with_runner(&detached, Path::new("/virtual/repo"), &base_req)
            .await
            .expect_err("detached HEAD without branch must fail");
        assert_eq!(err.code, "INVALID_INPUT");
        assert_eq!(
            err.reason_code.as_deref(),
            Some("detached_head_branch_required")
        );
    }

    #[tokio::test]
    async fn fake_runner_repo_commit_detects_branch_collision_and_commits_new_branch() {
        let collision_runner = FakeCommandRunner::git_repo()
            .with_git(&["symbolic-ref", "--quiet", "--short", "HEAD"], 1, "", "")
            .with_git(
                &["check-ref-format", "--branch", "feat/existing"],
                0,
                "",
                "",
            )
            .with_git(
                &[
                    "add",
                    "-A",
                    "--",
                    ".",
                    ":(exclude).workstation",
                    ":(exclude).workbench",
                ],
                0,
                "",
                "",
            )
            .with_git(
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--cached",
                    "--name-only",
                    "-z",
                ],
                0,
                "src/lib.rs\0",
                "",
            )
            .with_git(
                &[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    "refs/heads/feat/existing",
                ],
                0,
                "",
                "",
            );
        let collision_req = RepoCommitRequest {
            cwd: Some("/virtual/repo".into()),
            repo_path: None,
            task_id: None,
            message: "feat: commit".into(),
            branch: Some("feat/existing".into()),
            stage_all: Some(true),
            paths: vec![],
        };
        let err = repo_commit_with_runner(
            &collision_runner,
            Path::new("/virtual/repo"),
            &collision_req,
        )
        .await
        .expect_err("existing branch collision must fail");
        assert_eq!(err.code, "BRANCH_EXISTS");
        assert_eq!(err.reason_code.as_deref(), Some("branch_already_exists"));

        let success_runner = FakeCommandRunner::git_repo()
            .with_git(&["symbolic-ref", "--quiet", "--short", "HEAD"], 1, "", "")
            .with_git(
                &["check-ref-format", "--branch", "feat/new-branch"],
                0,
                "",
                "",
            )
            .with_git(
                &[
                    "add",
                    "-A",
                    "--",
                    ".",
                    ":(exclude).workstation",
                    ":(exclude).workbench",
                ],
                0,
                "",
                "",
            )
            .with_git(
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--cached",
                    "--name-only",
                    "-z",
                ],
                0,
                "src/a.rs\0src/b.rs\0",
                "",
            )
            .with_git(
                &[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    "refs/heads/feat/new-branch",
                ],
                1,
                "",
                "",
            )
            .with_git(&["checkout", "-b", "feat/new-branch"], 0, "", "")
            .with_git(&["commit", "-m", "feat: new branch"], 0, "", "")
            .with_git(
                &["rev-parse", "HEAD"],
                0,
                "1234567890abcdef1234567890abcdef12345678\n",
                "",
            );
        let success_req = RepoCommitRequest {
            cwd: Some("/virtual/repo".into()),
            repo_path: None,
            task_id: None,
            message: "feat: new branch".into(),
            branch: Some("feat/new-branch".into()),
            stage_all: Some(true),
            paths: vec![],
        };
        let resp =
            repo_commit_with_runner(&success_runner, Path::new("/virtual/repo"), &success_req)
                .await
                .expect("commit on new branch should succeed");
        assert!(resp.ok);
        assert_eq!(resp.branch, "feat/new-branch");
        assert_eq!(resp.short_sha, "1234567");
        assert!(resp.created_branch);
        assert_eq!(resp.committed_files, 2);
    }

    #[tokio::test]
    async fn fake_runner_repo_push_enforces_guardrails_and_handles_non_fast_forward() {
        let non_git = FakeCommandRunner::new().with_git(
            &["rev-parse", "--is-inside-work-tree"],
            128,
            "",
            "not a git repo",
        );
        let base_req = RepoPushRequest {
            cwd: Some("/virtual/repo".into()),
            repo_path: None,
            task_id: None,
            remote: Some("origin".into()),
            branch: None,
            force: None,
            force_with_lease: None,
        };
        let err = repo_push_with_runner(&non_git, Path::new("/virtual/repo"), &base_req)
            .await
            .expect_err("non-git push must fail");
        assert_eq!(err.code, "INVALID_INPUT");
        assert_eq!(err.reason_code.as_deref(), Some("not_git_repo"));

        for (force, force_with_lease) in [(Some(true), None), (None, Some(true))] {
            let req = RepoPushRequest {
                force,
                force_with_lease,
                ..base_req.clone()
            };
            let err = repo_push_with_runner(
                &FakeCommandRunner::git_repo(),
                Path::new("/virtual/repo"),
                &req,
            )
            .await
            .expect_err("force push must be denied");
            assert_eq!(err.code, "POLICY_DENIED");
            assert_eq!(err.reason_code.as_deref(), Some("force_push_forbidden"));
        }

        let detached = FakeCommandRunner::git_repo().with_git(
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            1,
            "",
            "",
        );
        let err = repo_push_with_runner(&detached, Path::new("/virtual/repo"), &base_req)
            .await
            .expect_err("detached push without branch must fail");
        assert_eq!(err.code, "INVALID_INPUT");
        assert_eq!(err.reason_code.as_deref(), Some("detached_head"));

        let protected = FakeCommandRunner::git_repo().with_git(
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            0,
            "main\n",
            "",
        );
        let err = repo_push_with_runner(&protected, Path::new("/virtual/repo"), &base_req)
            .await
            .expect_err("protected branch push must be denied");
        assert_eq!(err.code, "POLICY_DENIED");
        assert_eq!(err.reason_code.as_deref(), Some("protected_branch"));

        let rejected = FakeCommandRunner::git_repo()
            .with_git(
                &["symbolic-ref", "--quiet", "--short", "HEAD"],
                0,
                "feat/topic\n",
                "",
            )
            .with_git(
                &["push", "-u", "origin", "feat/topic"],
                1,
                "",
                " ! [rejected]        feat/topic -> feat/topic (non-fast-forward)\nerror: failed to push some refs",
            );
        let err = repo_push_with_runner(&rejected, Path::new("/virtual/repo"), &base_req)
            .await
            .expect_err("non-fast-forward push must return PUSH_REJECTED");
        assert_eq!(err.code, "PUSH_REJECTED");
        assert_eq!(err.reason_code.as_deref(), Some("non_fast_forward"));

        let ok_runner = FakeCommandRunner::git_repo()
            .with_git(
                &["symbolic-ref", "--quiet", "--short", "HEAD"],
                0,
                "feat/topic\n",
                "",
            )
            .with_git(
                &["push", "-u", "origin", "feat/topic"],
                0,
                "",
                "Branch 'feat/topic' set up to track 'origin/feat/topic'.\n",
            );
        let resp = repo_push_with_runner(&ok_runner, Path::new("/virtual/repo"), &base_req)
            .await
            .expect("normal push should succeed");
        assert!(resp.ok);
        assert_eq!(resp.upstream, "origin/feat/topic");
        assert_eq!(resp.branch, "feat/topic");
    }

    #[tokio::test]
    async fn fake_runner_github_create_draft_pr_covers_policies_errors_and_success() {
        let base_req = GithubCreateDraftPrRequest {
            cwd: Some("/virtual/repo".into()),
            repo_path: None,
            task_id: None,
            source_branch: "feat/isolated-pr".into(),
            target_branch: Some("main".into()),
            title: "Draft: isolated test".into(),
            body: Some("Body text".into()),
            draft: Some(true),
            auto_merge: Some(false),
        };

        let non_git = FakeCommandRunner::new().with_git(
            &["rev-parse", "--is-inside-work-tree"],
            128,
            "",
            "not a git repo",
        );
        let err =
            github_create_draft_pr_with_runner(&non_git, Path::new("/virtual/repo"), &base_req)
                .await
                .expect_err("non-git PR creation must fail");
        assert_eq!(err.code, "INVALID_INPUT");
        assert_eq!(err.reason_code.as_deref(), Some("not_git_repo"));

        let non_draft_req = GithubCreateDraftPrRequest {
            draft: Some(false),
            ..base_req.clone()
        };
        let err = github_create_draft_pr_with_runner(
            &FakeCommandRunner::git_repo(),
            Path::new("/virtual/repo"),
            &non_draft_req,
        )
        .await
        .expect_err("non-draft PR must be denied");
        assert_eq!(err.code, "POLICY_DENIED");
        assert_eq!(err.reason_code.as_deref(), Some("draft_only_policy"));

        let auto_merge_req = GithubCreateDraftPrRequest {
            auto_merge: Some(true),
            ..base_req.clone()
        };
        let err = github_create_draft_pr_with_runner(
            &FakeCommandRunner::git_repo(),
            Path::new("/virtual/repo"),
            &auto_merge_req,
        )
        .await
        .expect_err("auto_merge must be denied");
        assert_eq!(err.code, "POLICY_DENIED");
        assert_eq!(err.reason_code.as_deref(), Some("auto_merge_forbidden"));

        let validated_git = || {
            FakeCommandRunner::git_repo()
                .with_git(
                    &["check-ref-format", "--branch", "feat/isolated-pr"],
                    0,
                    "",
                    "",
                )
                .with_git(&["check-ref-format", "--branch", "main"], 0, "", "")
        };

        let missing_gh = validated_git().with_gh(GhCommandOutcome::NotFound);
        let err =
            github_create_draft_pr_with_runner(&missing_gh, Path::new("/virtual/repo"), &base_req)
                .await
                .expect_err("missing gh must fail");
        assert_eq!(err.code, "GH_CLI_UNAVAILABLE");
        assert_eq!(err.reason_code.as_deref(), Some("gh_not_found"));

        let unauth_gh = validated_git().with_gh(GhCommandOutcome::Output {
            success: false,
            stdout: String::new(),
            stderr: "To get started with GitHub CLI, please run:  gh auth login\n".into(),
        });
        let err =
            github_create_draft_pr_with_runner(&unauth_gh, Path::new("/virtual/repo"), &base_req)
                .await
                .expect_err("unauthenticated gh must fail");
        assert_eq!(err.code, "GH_AUTH_REQUIRED");
        assert_eq!(err.reason_code.as_deref(), Some("gh_auth_required"));

        let timeout_gh = validated_git().with_gh(GhCommandOutcome::TimedOut);
        let err =
            github_create_draft_pr_with_runner(&timeout_gh, Path::new("/virtual/repo"), &base_req)
                .await
                .expect_err("gh timeout must fail");
        assert_eq!(err.code, "GH_TIMEOUT");
        assert_eq!(err.reason_code.as_deref(), Some("gh_timeout"));

        let ok_gh = validated_git().with_gh(GhCommandOutcome::Output {
            success: true,
            stdout: "https://github.com/ToBeDefined/Workstation/pull/321\n".into(),
            stderr: String::new(),
        });
        let resp =
            github_create_draft_pr_with_runner(&ok_gh, Path::new("/virtual/repo"), &base_req)
                .await
                .expect("draft PR creation should succeed");
        assert!(resp.draft);
        assert_eq!(resp.number, Some(321));
        assert_eq!(
            resp.url,
            "https://github.com/ToBeDefined/Workstation/pull/321"
        );
        assert_eq!(resp.source_branch, "feat/isolated-pr");
        assert_eq!(resp.target_branch, "main");
        assert_eq!(
            ok_gh.gh_calls(),
            vec![vec![
                "pr",
                "create",
                "--draft",
                "--base",
                "main",
                "--head",
                "feat/isolated-pr",
                "--title",
                "Draft: isolated test",
                "--body",
                "Body text",
            ]]
        );
    }

    async fn init_temp_git_repo_with_commit(dir: &Path) {
        let (c, _, e) = run_git(dir, &["init", "-q"], 10_000).await;
        assert_eq!(c, 0, "git init failed: {e}");
        let _ = run_git(dir, &["config", "user.email", "test@example.com"], 10_000).await;
        let _ = run_git(dir, &["config", "user.name", "Test User"], 10_000).await;
        std::fs::write(dir.join("README.md"), "hello\n").unwrap();
        let (c, _, e) = run_git(dir, &["add", "."], 10_000).await;
        assert_eq!(c, 0, "git add failed: {e}");
        let (c, _, e) = run_git(dir, &["commit", "-m", "initial"], 10_000).await;
        assert_eq!(c, 0, "git commit failed: {e}");
    }

    #[tokio::test]
    async fn worktree_inspect_safe_remove_dirty_refusal_force_and_prune() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        init_temp_git_repo_with_commit(&repo).await;

        let wt1 = tmp.path().join("wt-clean");
        create_worktree(&repo, &wt1).await.unwrap();

        // Clean worktree inspection & repo root resolution
        let resolved_root = resolve_worktree_repo_root(&wt1)
            .await
            .expect("resolve_worktree_repo_root should find parent repo");
        assert_eq!(
            std::fs::canonicalize(&resolved_root).unwrap(),
            std::fs::canonicalize(&repo).unwrap()
        );
        let insp = inspect_worktree(Some(&repo), &wt1).await;
        assert!(insp.exists);
        assert!(insp.clean);
        assert_eq!(insp.dirty_count, 0);
        assert_eq!(insp.untracked_count, 0);
        assert_eq!(insp.ahead_of_repo_head, 0);

        // Untracked file makes worktree dirty -> non-forced remove refused with WORKTREE_DIRTY
        std::fs::write(wt1.join("untracked.txt"), "wip\n").unwrap();
        let insp_dirty = inspect_worktree(Some(&repo), &wt1).await;
        assert!(!insp_dirty.clean);
        assert_eq!(insp_dirty.dirty_count, 1);
        assert_eq!(insp_dirty.untracked_count, 1);

        let err = remove_worktree_safe(&repo, &wt1, false)
            .await
            .expect_err("dirty worktree must refuse non-forced removal");
        assert_eq!(err.code, "WORKTREE_DIRTY");
        assert_eq!(err.reason_code.as_deref(), Some("worktree_dirty"));
        assert!(wt1.exists());

        // Forced removal succeeds and prunes metadata
        let res = remove_worktree_safe(&repo, &wt1, true)
            .await
            .expect("forced removal must succeed");
        assert!(res.removed);
        assert!(res.pruned);
        assert!(!res.already_missing);
        assert!(!wt1.exists());

        // Commits ahead of main repo HEAD also trigger WORKTREE_DIRTY
        let wt2 = tmp.path().join("wt-ahead");
        create_worktree(&repo, &wt2).await.unwrap();
        std::fs::write(wt2.join("committed.txt"), "ahead\n").unwrap();
        let (c, _, _) = run_git(&wt2, &["add", "committed.txt"], 10_000).await;
        assert_eq!(c, 0);
        let (c, _, _) = run_git(&wt2, &["commit", "-m", "worktree commit"], 10_000).await;
        assert_eq!(c, 0);
        let insp_ahead = inspect_worktree(Some(&repo), &wt2).await;
        assert!(!insp_ahead.clean);
        assert_eq!(insp_ahead.dirty_count, 0);
        assert_eq!(insp_ahead.ahead_of_repo_head, 1);

        let err_ahead = remove_worktree_safe(&repo, &wt2, false)
            .await
            .expect_err("worktree ahead of main HEAD must refuse non-forced removal");
        assert_eq!(err_ahead.code, "WORKTREE_DIRTY");
        assert!(wt2.exists());

        // Manually deleting worktree dir + calling remove_worktree_safe succeeds idempotently and prunes
        std::fs::remove_dir_all(&wt2).unwrap();
        let res_missing = remove_worktree_safe(&repo, &wt2, false)
            .await
            .expect("missing worktree removal must succeed idempotently");
        assert!(!res_missing.removed);
        assert!(res_missing.pruned);
        assert!(res_missing.already_missing);

        // Clean worktree removes cleanly without force and prunes git metadata
        let wt3 = tmp.path().join("wt-clean-remove");
        create_worktree(&repo, &wt3).await.unwrap();
        let res_clean = remove_worktree_safe(&repo, &wt3, false)
            .await
            .expect("clean worktree removal must succeed");
        assert!(res_clean.removed);
        assert!(res_clean.pruned);
        assert!(!wt3.exists());

        prune_worktrees(&repo).await.unwrap();
        let (_, list_out, _) = run_git(&repo, &["worktree", "list", "--porcelain"], 10_000).await;
        assert!(!list_out.contains("wt-clean"));
        assert!(!list_out.contains("wt-ahead"));
        assert!(!list_out.contains("wt-clean-remove"));
    }

    #[tokio::test]
    async fn create_worktree_from_tree_restores_checkpoint_without_mutating_source() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let home = dir.path().join("home");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        let (code, _, err) = run_git(&repo, &["init"], 10_000).await;
        assert_eq!(code, 0, "git init failed: {err}");
        let _ = run_git(&repo, &["config", "user.email", "test@example.com"], 10_000).await;
        let _ = run_git(&repo, &["config", "user.name", "Test User"], 10_000).await;

        std::fs::write(repo.join("app.txt"), "v1\n").unwrap();
        let (code, _, err) = run_git(&repo, &["add", "."], 10_000).await;
        assert_eq!(code, 0, "git add failed: {err}");
        let (code, _, err) = run_git(&repo, &["commit", "-m", "initial"], 10_000).await;
        assert_eq!(code, 0, "git commit failed: {err}");

        // Snapshot at v1 + extra checkpoint file
        std::fs::write(repo.join("app.txt"), "checkpoint-v1\n").unwrap();
        std::fs::write(repo.join("cp_only.txt"), "at-checkpoint\n").unwrap();
        let (tree_oid, _ref_name) = create_checkpoint_snapshot(&repo, &home, "task_src", "run_1")
            .await
            .unwrap()
            .expect("git repo should produce checkpoint");

        // Mutate source repo after checkpoint
        std::fs::write(repo.join("app.txt"), "later-v2\n").unwrap();
        std::fs::write(repo.join("later.txt"), "created-later\n").unwrap();
        std::fs::remove_file(repo.join("cp_only.txt")).unwrap();

        let wt_dir = home.join("worktrees").join("task_fork");
        let wt_path = create_worktree_from_tree(&repo, &wt_dir, &home, "task_fork", &tree_oid)
            .await
            .expect("create_worktree_from_tree should succeed");
        assert_eq!(PathBuf::from(&wt_path), wt_dir);

        // Forked worktree matches checkpoint exactly
        assert_eq!(
            std::fs::read_to_string(wt_dir.join("app.txt")).unwrap(),
            "checkpoint-v1\n"
        );
        assert_eq!(
            std::fs::read_to_string(wt_dir.join("cp_only.txt")).unwrap(),
            "at-checkpoint\n"
        );
        assert!(!wt_dir.join("later.txt").exists());

        // Source repo remains untouched
        assert_eq!(
            std::fs::read_to_string(repo.join("app.txt")).unwrap(),
            "later-v2\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("later.txt")).unwrap(),
            "created-later\n"
        );
        assert!(!repo.join("cp_only.txt").exists());
    }

    #[tokio::test]
    async fn create_worktree_from_tree_cleans_up_worktree_on_invalid_tree_oid() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let home = dir.path().join("home");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        let (code, _, _) = run_git(&repo, &["init"], 10_000).await;
        assert_eq!(code, 0);
        let _ = run_git(&repo, &["config", "user.email", "test@example.com"], 10_000).await;
        let _ = run_git(&repo, &["config", "user.name", "Test User"], 10_000).await;
        std::fs::write(repo.join("app.txt"), "v1\n").unwrap();
        let _ = run_git(&repo, &["add", "."], 10_000).await;
        let _ = run_git(&repo, &["commit", "-m", "initial"], 10_000).await;

        let wt_dir = home.join("worktrees").join("task_bad_fork");
        let err = create_worktree_from_tree(
            &repo,
            &wt_dir,
            &home,
            "task_bad_fork",
            "0000000000000000000000000000000000000000",
        )
        .await
        .expect_err("invalid tree_oid must fail");
        assert_eq!(err.code, "NOT_FOUND");
        assert!(
            !wt_dir.exists(),
            "failed worktree directory must be cleaned up"
        );
    }

    #[tokio::test]
    async fn repo_apply_to_base_applies_tracked_and_untracked_and_keeps_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("base");
        let wt = tmp.path().join("wt_task_1");
        std::fs::create_dir_all(&base).unwrap();
        init_git_repo(&base).await;

        std::fs::write(base.join("lib.rs"), "pub fn v() -> i32 { 1 }\n").unwrap();
        let (c, _, e) = run_git(&base, &["add", "."], 10_000).await;
        assert_eq!(c, 0, "{e}");
        let (c, _, e) = run_git(&base, &["commit", "-m", "initial"], 10_000).await;
        assert_eq!(c, 0, "{e}");

        create_worktree(&base, &wt).await.unwrap();

        // Modify tracked file and create a nested untracked file in worktree.
        std::fs::write(wt.join("lib.rs"), "pub fn v() -> i32 { 2 }\n").unwrap();
        std::fs::create_dir_all(wt.join("nested")).unwrap();
        std::fs::write(wt.join("nested/new.txt"), "hello\nworld\n").unwrap();

        let resp =
            repo_apply_to_base_with_options(&wt, &base, "task_1", GitTrustOptions::default())
                .await
                .expect("clean apply should succeed");

        assert!(resp.ok);
        assert!(resp.worktree_kept);
        assert_eq!(resp.applied_files, vec!["lib.rs", "nested/new.txt"]);
        assert_eq!(resp.untracked_files, vec!["nested/new.txt"]);
        assert_eq!(resp.additions, 3);
        assert_eq!(resp.deletions, 1);

        // Base checkout now has both changes.
        assert_eq!(
            std::fs::read_to_string(base.join("lib.rs")).unwrap(),
            "pub fn v() -> i32 { 2 }\n"
        );
        assert_eq!(
            std::fs::read_to_string(base.join("nested/new.txt")).unwrap(),
            "hello\nworld\n"
        );
        // Worktree remains intact.
        assert!(wt.exists());
        assert_eq!(
            std::fs::read_to_string(wt.join("lib.rs")).unwrap(),
            "pub fn v() -> i32 { 2 }\n"
        );
    }

    #[tokio::test]
    async fn repo_apply_to_base_rejects_dirty_base_with_zero_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("base");
        let wt = tmp.path().join("wt_task_dirty");
        std::fs::create_dir_all(&base).unwrap();
        init_git_repo(&base).await;

        std::fs::write(base.join("a.txt"), "one\n").unwrap();
        let (c, _, _) = run_git(&base, &["add", "."], 10_000).await;
        assert_eq!(c, 0);
        let (c, _, _) = run_git(&base, &["commit", "-m", "init"], 10_000).await;
        assert_eq!(c, 0);

        create_worktree(&base, &wt).await.unwrap();
        std::fs::write(wt.join("a.txt"), "from-worktree\n").unwrap();
        std::fs::write(wt.join("new.txt"), "new-file\n").unwrap();

        // Make base checkout dirty.
        std::fs::write(base.join("local.tmp"), "uncommitted\n").unwrap();

        let err =
            repo_apply_to_base_with_options(&wt, &base, "task_dirty", GitTrustOptions::default())
                .await
                .unwrap_err();
        assert_eq!(err.code, "DIRTY_BASE");
        assert_eq!(err.reason_code.as_deref(), Some("dirty_base_checkout"));
        assert!(err.message.contains("local.tmp"));

        // Zero writes performed on base checkout.
        assert_eq!(
            std::fs::read_to_string(base.join("a.txt")).unwrap(),
            "one\n"
        );
        assert!(!base.join("new.txt").exists());
    }

    #[tokio::test]
    async fn repo_apply_to_base_rejects_conflicting_hunk_with_zero_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("base");
        let wt = tmp.path().join("wt_task_conflict");
        std::fs::create_dir_all(&base).unwrap();
        init_git_repo(&base).await;

        std::fs::write(base.join("conflict.txt"), "line1\nline2\n").unwrap();
        let (c, _, _) = run_git(&base, &["add", "."], 10_000).await;
        assert_eq!(c, 0);
        let (c, _, _) = run_git(&base, &["commit", "-m", "init"], 10_000).await;
        assert_eq!(c, 0);

        create_worktree(&base, &wt).await.unwrap();
        // Worktree edits conflict.txt and adds an untracked file.
        std::fs::write(wt.join("conflict.txt"), "worktree-edit\nline2\n").unwrap();
        std::fs::write(wt.join("extra.txt"), "should-not-be-copied\n").unwrap();

        // Base advances with a conflicting commit so base is clean, but patch fails --check.
        std::fs::write(base.join("conflict.txt"), "base-diverged\nline2\n").unwrap();
        let (c, _, _) = run_git(&base, &["add", "."], 10_000).await;
        assert_eq!(c, 0);
        let (c, _, _) = run_git(&base, &["commit", "-m", "diverge"], 10_000).await;
        assert_eq!(c, 0);

        let err = repo_apply_to_base_with_options(
            &wt,
            &base,
            "task_conflict",
            GitTrustOptions::default(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "APPLY_CONFLICT");
        assert_eq!(err.reason_code.as_deref(), Some("patch_conflict"));
        assert!(err.message.contains("conflict.txt"));

        // Zero partial writes on base checkout (neither conflict.txt nor extra.txt mutated).
        assert_eq!(
            std::fs::read_to_string(base.join("conflict.txt")).unwrap(),
            "base-diverged\nline2\n"
        );
        assert!(!base.join("extra.txt").exists());
    }

    #[tokio::test]
    async fn fake_runner_github_read_only_pr_rpcs_parse_list_view_diff_checks_and_comments() {
        let list_json = serde_json::json!([
            {
                "number": 142,
                "title": "Add GitHub PR status and CI check polling",
                "state": "OPEN",
                "isDraft": true,
                "headRefName": "feat/github-pr-loop",
                "baseRefName": "main",
                "url": "https://github.com/ToBeDefined/Workstation/pull/142",
                "author": { "login": "alice" },
                "body": "Implements background polling",
                "headRefOid": "abc1234",
                "updatedAt": "2027-01-01T00:00:00Z",
                "statusCheckRollup": [
                    { "name": "cargo fmt", "status": "COMPLETED", "conclusion": "SUCCESS" },
                    { "name": "cargo clippy", "status": "COMPLETED", "conclusion": "SUCCESS" },
                    { "name": "cargo test", "status": "COMPLETED", "conclusion": "FAILURE" }
                ]
            }
        ])
        .to_string();
        let list_runner = FakeCommandRunner::git_repo().with_gh(GhCommandOutcome::Output {
            success: true,
            stdout: list_json,
            stderr: String::new(),
        });
        let listed = github_list_prs_with_runner(
            &list_runner,
            Path::new("/virtual/repo"),
            Some("opened"),
            Some(20),
        )
        .await
        .expect("listPrs should succeed");
        assert_eq!(listed.repo.as_deref(), Some("ToBeDefined/Workstation"));
        assert_eq!(listed.prs.len(), 1);
        assert_eq!(listed.prs[0].number, 142);
        assert_eq!(listed.prs[0].state, "open");
        assert!(listed.prs[0].draft);
        assert_eq!(listed.prs[0].ci_status, "fail");
        assert_eq!(listed.prs[0].checks_passed, 2);
        assert_eq!(listed.prs[0].checks_failed, 1);

        // gh pr checks often exits non-zero (1 or 8) while emitting valid JSON on stdout
        let checks_json = serde_json::json!([
            { "name": "cargo fmt", "state": "SUCCESS", "bucket": "pass", "workflow": "CI", "link": "https://example.com/1" },
            { "name": "cargo test", "state": "FAILURE", "bucket": "fail", "workflow": "CI", "description": "1 test failed", "link": "https://example.com/2" },
            { "name": "desktop-e2e", "state": "PENDING", "bucket": "pending", "workflow": "CI", "link": "https://example.com/3" }
        ])
        .to_string();
        let checks_runner = FakeCommandRunner::git_repo().with_gh(GhCommandOutcome::Output {
            success: false,
            stdout: checks_json,
            stderr: String::new(),
        });
        let checks =
            github_get_pr_checks_with_runner(&checks_runner, Path::new("/virtual/repo"), 142)
                .await
                .expect("getPrChecks should parse valid JSON even on non-zero exit");
        assert_eq!(checks.summary.total, 3);
        assert_eq!(checks.summary.passed, 1);
        assert_eq!(checks.summary.failed, 1);
        assert_eq!(checks.summary.pending, 1);
        assert_eq!(checks.summary.ci_status, "fail");

        // Unified diff parsing
        let sample_diff = concat!(
            "diff --git a/src/server/gitops.rs b/src/server/gitops.rs\n",
            "index 1111111..2222222 100644\n",
            "--- a/src/server/gitops.rs\n",
            "+++ b/src/server/gitops.rs\n",
            "@@ -1,2 +1,3 @@\n",
            " fn a() {}\n",
            "-fn old() {}\n",
            "+fn new1() {}\n",
            "+fn new2() {}\n",
        );
        let diff_runner = FakeCommandRunner::git_repo().with_gh(GhCommandOutcome::Output {
            success: true,
            stdout: sample_diff.into(),
            stderr: String::new(),
        });
        let (files, patch, summary) =
            github_get_pr_diff_with_runner(&diff_runner, Path::new("/virtual/repo"), 142)
                .await
                .expect("getPrDiff should succeed");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "src/server/gitops.rs");
        assert_eq!(files[0].additions, 2);
        assert_eq!(files[0].deletions, 1);
        assert_eq!(summary["additions"], 2);
        assert!(patch.contains("fn new2()"));

        // Both inline review comments and issue comments merged
        let review_json = serde_json::json!([
            {
                "id": 101,
                "user": { "login": "mchen-arch" },
                "body": "Handle gh CLI timeout cleanly here",
                "path": "src/server/gitops.rs",
                "line": 42,
                "created_at": "2027-01-01T00:01:00Z",
                "html_url": "https://github.com/ToBeDefined/Workstation/pull/142#discussion_r101"
            }
        ])
        .to_string();
        let issue_json = serde_json::json!([
            {
                "id": 202,
                "user": { "login": "elena-rostova" },
                "body": "Please add unit tests for auth failures",
                "created_at": "2027-01-01T00:02:00Z",
                "html_url": "https://github.com/ToBeDefined/Workstation/pull/142#issuecomment-202"
            }
        ])
        .to_string();
        let comments_runner = FakeCommandRunner::git_repo()
            .with_gh(GhCommandOutcome::Output {
                success: true,
                stdout: review_json,
                stderr: String::new(),
            })
            .with_gh(GhCommandOutcome::Output {
                success: true,
                stdout: issue_json,
                stderr: String::new(),
            });
        let comments =
            github_get_pr_comments_with_runner(&comments_runner, Path::new("/virtual/repo"), 142)
                .await
                .expect("getPrComments should succeed");
        assert_eq!(comments.comments.len(), 2);
        assert_eq!(comments.comments[0].kind, "review");
        assert_eq!(
            comments.comments[0].path.as_deref(),
            Some("src/server/gitops.rs")
        );
        assert_eq!(comments.comments[0].line, Some(42));
        assert_eq!(comments.comments[1].kind, "issue");
        assert_eq!(comments.comments[1].path, None);

        // Verify all gh api calls are strictly GET
        for call in comments_runner.gh_calls() {
            assert_eq!(call[0], "api");
            assert_eq!(call[1], "-X");
            assert_eq!(call[2], "GET");
        }
    }

    #[test]
    fn parse_numstat_z_handles_modified_binary_and_renamed_entries() {
        let raw = concat!(
            "12\t4\tsrc/main.rs\0",
            "-\t-\tassets/logo.png\0",
            "3\t1\t\0old/name.rs\0new/name.rs\0",
        );
        let stats = parse_numstat_z(raw);
        assert_eq!(stats.get("src/main.rs"), Some(&(12, 4)));
        assert_eq!(stats.get("assets/logo.png"), Some(&(0, 0)));
        assert_eq!(stats.get("new/name.rs"), Some(&(3, 1)));
        assert_eq!(stats.len(), 3);
    }
}
