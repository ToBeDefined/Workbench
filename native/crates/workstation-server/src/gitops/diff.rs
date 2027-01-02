use super::*;

pub(super) const MAX_DIFF_FILE_BYTES: usize = 1024 * 1024;
pub(super) const MAX_DIFF_PATCH_BYTES: usize = 4 * 1024 * 1024;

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

pub(super) struct ParsedStatusEntry {
    path: String,
    old_path: Option<String>,
    status_label: &'static str,
    staged: bool,
    unstaged: bool,
    is_untracked: bool,
}

pub(super) fn parse_porcelain_z_entries(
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

pub(super) fn parse_numstat_z(raw: &str) -> std::collections::HashMap<String, (i64, i64)> {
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

pub(super) async fn git_diff_numstat(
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

pub(super) fn read_working_tree_file_sync(cwd: &Path, canon_cwd: &Path, rel_path: &str) -> String {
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

pub(super) fn count_lines_capped_sync(
    cwd: &Path,
    canon_cwd: &Path,
    rel_path: &str,
    max_bytes: usize,
) -> i64 {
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

pub(super) async fn batch_git_cat_file(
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

pub(super) fn format_untracked_patch(path: &str, new_content: &str) -> String {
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
