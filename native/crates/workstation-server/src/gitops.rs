use crate::types::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;

pub async fn run_git(cwd: &Path, args: &[&str], timeout_ms: u64) -> (i64, String, String) {
    run_git_with_env(cwd, args, &[], timeout_ms).await
}

pub async fn run_git_with_env(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    timeout_ms: u64,
) -> (i64, String, String) {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd.env("GIT_TERMINAL_PROMPT", "0").env("GIT_PAGER", "cat");
    for (k, v) in envs {
        cmd.env(k, v);
    }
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

pub async fn delete_checkpoint_ref(cwd: &Path, ref_name: &str) {
    if ref_name.is_empty() || !is_git_repo(cwd).await {
        return;
    }
    let _ = run_git(cwd, &["update-ref", "-d", ref_name], 10_000).await;
}

pub fn cleanup_checkpoint_dir(home: &Path, task_id: &str) {
    let dir = home.join("checkpoints").join(sanitize_ref_segment(task_id));
    if dir.exists() {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

pub async fn is_git_repo(cwd: &Path) -> bool {
    let (code, _, _) = run_git(cwd, &["rev-parse", "--is-inside-work-tree"], 10_000).await;
    code == 0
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

const MAX_DIFF_FILE_BYTES: usize = 1024 * 1024;
const MAX_DIFF_PATCH_BYTES: usize = 4 * 1024 * 1024;

struct ParsedStatusEntry {
    path: String,
    old_path: Option<String>,
    status_label: &'static str,
    staged: bool,
    unstaged: bool,
    is_untracked: bool,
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
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    cmd.env("GIT_TERMINAL_PROMPT", "0").env("GIT_PAGER", "cat");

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

    let parts: Vec<&str> = status_out.split('\0').collect();
    let mut parsed_entries = Vec::new();
    let mut i = 0usize;
    while i < parts.len() && parsed_entries.len() < 100 {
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

    let mut tracked_indices: Vec<usize> = Vec::new();
    let mut tracked_specs: Vec<String> = Vec::new();
    let mut tracked_diff_paths: Vec<String> = Vec::new();
    for (idx, entry) in parsed_entries.iter().enumerate() {
        if !entry.is_untracked {
            tracked_indices.push(idx);
            let old_p = entry.old_path.as_deref().unwrap_or(&entry.path);
            tracked_specs.push(format!("HEAD:{}", old_p));
            tracked_diff_paths.push(entry.path.clone());
            if let Some(op) = &entry.old_path
                && op != &entry.path
            {
                tracked_diff_paths.push(op.clone());
            }
        }
    }

    let cwd_path = cwd.to_path_buf();
    let read_new_contents_fut = async {
        let canon_cwd = tokio::fs::canonicalize(&cwd_path)
            .await
            .unwrap_or_else(|_| cwd_path.clone());
        let mut contents = Vec::with_capacity(parsed_entries.len());
        for entry in &parsed_entries {
            let full = cwd_path.join(&entry.path);
            let content = if let Ok(canon_full) = tokio::fs::canonicalize(&full).await {
                if canon_full.starts_with(&canon_cwd)
                    && !crate::drivers::has_sensitive_dir_component(&canon_full)
                    && tokio::fs::metadata(&canon_full)
                        .await
                        .map(|m| m.is_file())
                        .unwrap_or(false)
                {
                    read_capped_async(&canon_full, MAX_DIFF_FILE_BYTES).await
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            contents.push(content);
        }
        contents
    };

    let cat_file_fut = batch_git_cat_file(cwd, &tracked_specs, MAX_DIFF_FILE_BYTES, 30_000);

    let diff_fut = async {
        if tracked_diff_paths.is_empty() {
            return (0i64, String::new());
        }
        let mut args: Vec<&str> = Vec::with_capacity(5 + tracked_diff_paths.len());
        args.extend(["diff", "--no-ext-diff", "-M", "HEAD", "--"]);
        for p in &tracked_diff_paths {
            args.push(p.as_str());
        }
        let (dc, patch_txt, _) = run_git(cwd, &args, 30_000).await;
        if dc == 0 {
            (dc, patch_txt)
        } else {
            // Unborn HEAD (empty repo with staged files): fall back to a single --cached diff.
            let mut cached_args: Vec<&str> = Vec::with_capacity(4 + tracked_diff_paths.len());
            cached_args.extend(["diff", "--no-ext-diff", "--cached", "--"]);
            for p in &tracked_diff_paths {
                cached_args.push(p.as_str());
            }
            let (cc, cached_txt, _) = run_git(cwd, &cached_args, 30_000).await;
            (cc, cached_txt)
        }
    };

    let (new_contents, tracked_old_contents, (_diff_code, tracked_patch)) =
        tokio::join!(read_new_contents_fut, cat_file_fut, diff_fut);

    let mut old_contents = vec![String::new(); parsed_entries.len()];
    for (pos, entry_idx) in tracked_indices.into_iter().enumerate() {
        if let Some(val) = tracked_old_contents.get(pos) {
            old_contents[entry_idx] = val.clone();
        }
    }

    let mut patches = String::new();
    if !tracked_patch.is_empty() {
        patches.push_str(&tracked_patch);
        if !tracked_patch.ends_with('\n') {
            patches.push('\n');
        }
    }

    let mut files = Vec::with_capacity(parsed_entries.len());
    for ((entry, new_content), old_content) in parsed_entries
        .into_iter()
        .zip(new_contents)
        .zip(old_contents)
    {
        let (adds, dels) = count_line_delta(&old_content, &new_content);
        if entry.is_untracked
            || (tracked_patch.is_empty()
                && entry.status_label == "added"
                && !new_content.is_empty())
        {
            patches.push_str(&format_untracked_patch(&entry.path, &new_content));
        }
        files.push(DiffFileEntry {
            path: entry.path,
            old_path: entry.old_path,
            status: entry.status_label.to_string(),
            old_content,
            new_content,
            additions: adds,
            deletions: dels,
            staged: entry.staged,
            unstaged: entry.unstaged,
        });
    }

    let summary = json!({
        "cwd": cwd,
        "isGitRepo": true,
        "files": files.len(),
        "additions": files.iter().map(|f| f.additions).sum::<i64>(),
        "deletions": files.iter().map(|f| f.deletions).sum::<i64>(),
        "truncated": patches.len() > MAX_DIFF_PATCH_BYTES || parts.len() > 200,
    });
    Ok((
        files,
        truncate_bytes(&patches, MAX_DIFF_PATCH_BYTES),
        summary,
    ))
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

async fn read_capped_async(path: &Path, max: usize) -> String {
    use tokio::io::AsyncReadExt;
    let Ok(file) = tokio::fs::File::open(path).await else {
        return String::new();
    };
    let mut buf = Vec::new();
    if file
        .take((max.saturating_add(4)) as u64)
        .read_to_end(&mut buf)
        .await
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

fn count_line_delta(old: &str, new: &str) -> (i64, i64) {
    use std::collections::HashMap;
    let mut counts: HashMap<&str, i64> = HashMap::new();
    for l in old.lines() {
        *counts.entry(l).or_insert(0) += 1;
    }
    let mut adds = 0i64;
    for l in new.lines() {
        let e = counts.entry(l).or_insert(0);
        if *e > 0 {
            *e -= 1;
        } else {
            adds += 1;
        }
    }
    let dels: i64 = counts.values().filter(|&&v| v > 0).sum();
    (adds, dels)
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
}
