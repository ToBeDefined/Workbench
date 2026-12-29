use crate::types::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;

pub async fn run_git(cwd: &Path, args: &[&str], timeout_ms: u64) -> (i64, String, String) {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd).args(args)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    cmd.env("GIT_TERMINAL_PROMPT", "0").env("GIT_PAGER", "cat");
    let res = tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), cmd.output()).await;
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

pub fn is_git_repo(cwd: &Path) -> bool {
    std::process::Command::new("git")
        .arg("-C").arg(cwd).args(["rev-parse", "--is-inside-work-tree"])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .status().map(|s| s.success()).unwrap_or(false)
}

pub async fn create_worktree(repo_cwd: &Path, target_dir: &Path) -> RpcResult<String> {
    if let Some(parent) = target_dir.parent() {
        std::fs::create_dir_all(parent).map_err(internal_err)?;
    }
    let t = target_dir.to_string_lossy().to_string();
    let (code, _out, err) = run_git(repo_cwd, &["worktree", "add", "--detach", &t, "HEAD"], 60_000).await;
    if code != 0 {
        return Err(RpcError::new("WORKSPACE_ERROR", format!("git worktree add failed: {}", err)).with_reason("worktree_create_failed"));
    }
    Ok(t)
}

pub async fn remove_worktree(repo_cwd: &Path, target_dir: &Path) {
    let t = target_dir.to_string_lossy().to_string();
    let _ = run_git(repo_cwd, &["worktree", "remove", "--force", &t], 60_000).await;
}

pub async fn repo_diff(cwd: &Path) -> RpcResult<(Vec<DiffFileEntry>, String, Value)> {
    if !is_git_repo(cwd) {
        return Ok((Vec::new(), String::new(), json!({ "cwd": cwd, "isGitRepo": false, "files": 0 })));
    }
    let (code, status_out, _) = run_git(cwd, &["status", "--porcelain=v1", "-z", "--untracked-files=all"], 20_000).await;
    if code != 0 {
        return Err(RpcError::new("WORKSPACE_ERROR", "git status failed"));
    }
    let mut files = Vec::new();
    let mut patches = String::new();
    let cwd_path = cwd.to_path_buf();

    let parts: Vec<&str> = status_out.split('\0').collect();
    let mut i = 0usize;
    while i < parts.len() && files.len() < 100 {
        let entry = parts[i];
        i += 1;
        if entry.len() < 4 { continue; }
        let xy = &entry[..2];
        let mut path = entry[3..].to_string();
        let mut old_path = None;
        if xy.starts_with('R') || xy.starts_with('C') {
            if i < parts.len() {
                old_path = Some(path.clone());
                path = parts[i].to_string();
                i += 1;
            }
        }
        if path.starts_with(".git/") { continue; }
        let full = cwd_path.join(&path);
        let new_content = if full.is_file() {
            read_capped(&full, 1024 * 1024)
        } else { String::new() };
        let old_path_str = old_path.clone().unwrap_or_else(|| path.clone());
        let old_content = if xy == "??" {
            String::new()
        } else {
            let (gc, gout, _) = run_git(cwd, &["show", &format!("HEAD:{}", old_path_str)], 10_000).await;
            if gc == 0 { truncate_bytes(&gout, 1024 * 1024) } else { String::new() }
        };
        let status_label = if xy == "??" { "added" } else if xy.contains('D') { "deleted" } else if xy.contains('R') { "renamed" } else { "modified" };
        let (adds, dels) = count_line_delta(&old_content, &new_content);
        let (_, patch_txt, _) = run_git(cwd, &["diff", "--no-ext-diff", "HEAD", "--", &path], 10_000).await;
        if xy == "??" {
            patches.push_str(&format!("--- /dev/null\n+++ b/{}\n", path));
        } else {
            patches.push_str(&patch_txt);
        }
        files.push(DiffFileEntry {
            path, old_path, status: status_label.to_string(),
            old_content, new_content, additions: adds, deletions: dels,
        });
    }

    let summary = json!({
        "cwd": cwd,
        "isGitRepo": true,
        "files": files.len(),
        "additions": files.iter().map(|f| f.additions).sum::<i64>(),
        "deletions": files.iter().map(|f| f.deletions).sum::<i64>(),
    });
    Ok((files, truncate_bytes(&patches, 4 * 1024 * 1024), summary))
}

fn read_capped(path: &PathBuf, max: usize) -> String {
    match std::fs::read(path) {
        Ok(b) => truncate_bytes(&String::from_utf8_lossy(&b), max),
        Err(_) => String::new(),
    }
}

fn truncate_bytes(s: &str, max: usize) -> String {
    if s.len() <= max { return s.to_string(); }
    let mut end = max;
    while !s.is_char_boundary(end) && end > 0 { end -= 1; }
    s[..end].to_string()
}

fn count_line_delta(old: &str, new: &str) -> (i64, i64) {
    use std::collections::HashMap;
    let mut counts: HashMap<&str, i64> = HashMap::new();
    for l in old.lines() { *counts.entry(l).or_insert(0) += 1; }
    let mut adds = 0i64;
    for l in new.lines() {
        let e = counts.entry(l).or_insert(0);
        if *e > 0 { *e -= 1; } else { adds += 1; }
    }
    let dels: i64 = counts.values().filter(|&&v| v > 0).sum();
    (adds, dels)
}
