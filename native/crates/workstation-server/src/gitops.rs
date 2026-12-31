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
        let path = entry[3..].to_string();
        let mut old_path = None;
        if xy.starts_with('R') || xy.starts_with('C') {
            if i < parts.len() {
                old_path = Some(parts[i].to_string());
                i += 1;
            }
        }
        if crate::drivers::has_sensitive_dir_component(Path::new(&path)) { continue; }
        let full = cwd_path.join(&path);
        let new_content = if let Ok(canon_full) = std::fs::canonicalize(&full) {
            let canon_cwd = std::fs::canonicalize(&cwd_path).unwrap_or_else(|_| cwd_path.clone());
            if canon_full.starts_with(&canon_cwd)
                && !crate::drivers::has_sensitive_dir_component(&canon_full)
                && canon_full.is_file()
            {
                read_capped(&canon_full, 1024 * 1024)
            } else {
                String::new()
            }
        } else { String::new() };
        let old_path_str = old_path.clone().unwrap_or_else(|| path.clone());
        let old_content = if xy == "??" {
            String::new()
        } else {
            let (gc, gout, _) = run_git(cwd, &["show", &format!("HEAD:{}", old_path_str)], 10_000).await;
            if gc == 0 { truncate_bytes(&gout, 1024 * 1024) } else { String::new() }
        };
        let xy_bytes = xy.as_bytes();
        let x_ch = xy_bytes.first().copied().unwrap_or(b' ') as char;
        let y_ch = xy_bytes.get(1).copied().unwrap_or(b' ') as char;
        let (staged, unstaged) = if xy == "??" {
            (false, true)
        } else {
            (x_ch != ' ' && x_ch != '?', y_ch != ' ')
        };
        let status_label = if xy == "??" {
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
        let (adds, dels) = count_line_delta(&old_content, &new_content);
        let (_, patch_txt, _) = run_git(cwd, &["diff", "--no-ext-diff", "-M", "HEAD", "--", &path], 10_000).await;
        if xy == "??" {
            patches.push_str(&format_untracked_patch(&path, &new_content));
        } else if !patch_txt.is_empty() {
            patches.push_str(&patch_txt);
            if !patch_txt.ends_with('\n') { patches.push('\n'); }
        } else if status_label == "added" && !new_content.is_empty() {
            let (_, cached_txt, _) = run_git(cwd, &["diff", "--no-ext-diff", "--cached", "--", &path], 10_000).await;
            if !cached_txt.is_empty() {
                patches.push_str(&cached_txt);
                if !cached_txt.ends_with('\n') { patches.push('\n'); }
            } else {
                patches.push_str(&format_untracked_patch(&path, &new_content));
            }
        }
        files.push(DiffFileEntry {
            path, old_path, status: status_label.to_string(),
            old_content, new_content, additions: adds, deletions: dels,
            staged, unstaged,
        });
    }

    let summary = json!({
        "cwd": cwd,
        "isGitRepo": true,
        "files": files.len(),
        "additions": files.iter().map(|f| f.additions).sum::<i64>(),
        "deletions": files.iter().map(|f| f.deletions).sum::<i64>(),
        "truncated": patches.len() > 4 * 1024 * 1024 || parts.len() > 200,
    });
    Ok((files, truncate_bytes(&patches, 4 * 1024 * 1024), summary))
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
            return Err(RpcError::forbidden("不允许路径穿越或访问 .git 目录").with_reason("path_traversal"));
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
    if !is_git_repo(cwd) {
        return Err(RpcError::new("WORKSPACE_ERROR", "not a git repository"));
    }
    let norm = validate_repo_rel_path(cwd, rel_path)?;
    let (code, _out, err) = run_git(cwd, &["add", "--", &norm], 15_000).await;
    if code != 0 {
        return Err(RpcError::new("WORKSPACE_ERROR", format!("git add failed: {}", err.trim())));
    }
    Ok(json!({ "ok": true, "path": norm, "action": "stage" }))
}

pub async fn repo_unstage(cwd: &Path, rel_path: &str) -> RpcResult<Value> {
    if !is_git_repo(cwd) {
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
        return Err(RpcError::new("WORKSPACE_ERROR", format!("git unstage failed: {}", err.trim())));
    }
    Ok(json!({ "ok": true, "path": norm, "action": "unstage" }))
}

pub async fn repo_discard(cwd: &Path, rel_path: &str, protected_paths: &[String]) -> RpcResult<Value> {
    if !is_git_repo(cwd) {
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
            return Err(RpcError::new("WORKSPACE_ERROR", format!("git checkout HEAD failed: {}", err.trim())));
        }
        Ok(json!({ "ok": true, "path": norm, "action": "discard", "mode": "restored_head" }))
    } else {
        let _ = run_git(cwd, &["rm", "--cached", "-f", "--ignore-unmatch", "--", &norm], 15_000).await;
        let full = cwd.join(&norm);
        if full.symlink_metadata().is_ok() {
            if full.is_dir() && !full.symlink_metadata().map(|m| m.file_type().is_symlink()).unwrap_or(false) {
                return Err(RpcError::forbidden("不允许直接删除目录"));
            }
            std::fs::remove_file(&full)
                .map_err(|e| RpcError::new("WORKSPACE_ERROR", format!("delete untracked file failed: {}", e)))?;
        }
        Ok(json!({ "ok": true, "path": norm, "action": "discard", "mode": "deleted_untracked" }))
    }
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

pub async fn repo_tree(root: &Path, subdir: &str, limit: i64, server_home: &Path) -> RpcResult<Value> {
    let root = std::fs::canonicalize(root).map_err(|e| RpcError::not_found(format!("工程目录不存在: {}", e)))?;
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
    let target = if rel.is_empty() { root.clone() } else { root.join(rel) };
    let canon = std::fs::canonicalize(&target).map_err(|e| RpcError::not_found(format!("目录不存在: {}", e)))?;
    if !canon.starts_with(&root) { return Err(RpcError::forbidden("目录越界")); }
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
            ".git" | ".ssh" | ".gnupg" | ".aws" | ".kube" | ".docker"
                | "node_modules" | "target" | "DerivedData" | ".gradle" | "Pods" | ".build"
        ) {
            continue;
        }
        let ft = match e.file_type() { Ok(f) => f, Err(_) => continue };
        let p = e.path();
        if crate::workspace::is_inside_server_home(&p, server_home) {
            continue;
        }
        let rel_p = p.strip_prefix(&root).unwrap_or(&p).to_string_lossy().replace('\\', "/");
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
    let parent: Value = if rel.is_empty() { Value::Null } else {
        let pdir = std::path::Path::new(rel).parent().map(|x| x.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        json!(pdir)
    };
    Ok(json!({ "cwd": root.to_string_lossy(), "subdir": rel, "parent": parent, "entries": dirs }))
}

pub async fn repo_read_file(root: &Path, rel: &str, server_home: &Path) -> RpcResult<Value> {
    let root = std::fs::canonicalize(root).map_err(|e| RpcError::not_found(format!("工程目录不存在: {}", e)))?;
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
    let content = crate::drivers::read_workspace_file(
        &root.to_string_lossy(),
        &canon.to_string_lossy(),
    )
    .map_err(RpcError::forbidden)?;
    let total_bytes = content.len();
    let max_chars = 512 * 1024;
    let (text, truncated) = if content.len() > max_chars {
        (truncate_chars(&content, max_chars), true)
    } else { (content, false) };
    let lines = text.lines().count();
    Ok(json!({ "path": r, "content": text, "truncated": truncated, "totalBytes": total_bytes, "lines": lines }))
}
