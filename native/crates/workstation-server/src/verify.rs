use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::Semaphore;
use workstation_log_digest::{DigestLimits, LogDigestAccumulator};

pub const VERIFY_TIMEOUT_MS: u64 = 10 * 60_000;
const MAX_CAPTURE_BYTES: usize = 2 * 1024 * 1024;
pub const TREE_HASH_MAX_CONCURRENCY: usize = 2;

pub fn tree_hash_semaphore() -> &'static Arc<Semaphore> {
    static SEM: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SEM.get_or_init(|| Arc::new(Semaphore::new(TREE_HASH_MAX_CONCURRENCY)))
}

pub struct CommandOutcome {
    pub command: String,
    pub exit_code: i64,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration_ms: i64,
    pub stdout: String,
    pub stderr: String,
}

pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'@' | b':' | b'-')
        })
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn is_valid_xcode_scheme_stem(stem: &str) -> bool {
    !stem.is_empty() && !stem.starts_with('-') && !stem.chars().any(|c| c.is_ascii_control())
}

pub fn detect_verify_commands(cwd: &Path) -> Vec<String> {
    let mut cmds = Vec::new();
    let mut push = |c: String| {
        if !cmds.contains(&c) {
            cmds.push(c);
        }
    };
    if cwd.join("Cargo.toml").is_file() {
        push("cargo test".to_string());
    }
    if cwd.join("Package.swift").is_file() {
        push("swift test".to_string());
    }
    if cwd.join("go.mod").is_file() {
        push("go test ./...".to_string());
    }
    if cwd.join("package.json").is_file()
        && let Ok(txt) = std::fs::read_to_string(cwd.join("package.json"))
        && let Ok(v) = serde_json::from_str::<Value>(&txt)
        && let Some(t) = v
            .get("scripts")
            .and_then(|s| s.get("test"))
            .and_then(Value::as_str)
        && !t.contains("no test specified")
    {
        if cwd.join("pnpm-lock.yaml").exists() {
            push("pnpm test".to_string());
        } else if cwd.join("yarn.lock").exists() {
            push("yarn test".to_string());
        } else {
            push("npm test".to_string());
        }
    }
    if cwd.join("gradlew").exists() {
        push("./gradlew testDebugUnitTest".to_string());
    }
    if !cwd.join("Package.swift").is_file()
        && let Ok(rd) = std::fs::read_dir(cwd)
    {
        let mut xcode_name: Option<String> = None;
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(stem) = name.strip_suffix(".xcworkspace")
                && is_valid_xcode_scheme_stem(stem)
            {
                xcode_name = Some(stem.to_string());
                break;
            }
            if xcode_name.is_none()
                && let Some(stem) = name.strip_suffix(".xcodeproj")
                && is_valid_xcode_scheme_stem(stem)
            {
                xcode_name = Some(stem.to_string());
            }
        }
        if let Some(scheme) = xcode_name {
            push(format!(
                "xcodebuild build -scheme {} -destination 'generic/platform=iOS Simulator' CODE_SIGNING_ALLOWED=NO",
                shell_quote(&scheme)
            ));
        }
    }
    if cwd.join("verify.sh").is_file() {
        push("bash verify.sh".to_string());
    }
    cmds
}

pub fn extract_script_protected_paths(commands: &[String], cwd: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for cmd in commands {
        let normalized = cmd
            .replace("&&", " ")
            .replace("||", " ")
            .replace([';', '|'], " ");
        for raw in normalized.split_whitespace() {
            let tok =
                raw.trim_matches(|c| c == '"' || c == '\'' || c == '`' || c == '(' || c == ')');
            if tok.is_empty()
                || tok.starts_with('-')
                || tok.starts_with('/')
                || tok.contains("..")
                || tok.contains('$')
            {
                continue;
            }
            let mut clean = tok;
            while let Some(rest) = clean.strip_prefix("./") {
                clean = rest;
            }
            if clean.is_empty() || clean.starts_with('/') || clean.contains('=') {
                continue;
            }
            let script_like = clean.ends_with(".sh")
                || clean.ends_with(".py")
                || clean.ends_with(".rb")
                || clean.ends_with(".spec.ts")
                || clean.ends_with(".spec.js")
                || clean == "Makefile"
                || clean.ends_with("/Makefile")
                || clean == "justfile";
            if (script_like || (clean.contains('/') && cwd.join(clean).is_file()))
                && !out.iter().any(|x| x == clean)
            {
                out.push(clean.to_string());
            }
        }
    }
    out
}

pub fn tree_hash_of_sync(cwd: &Path) -> (String, u64) {
    let th = workstation_tree_hash::compute_tree_oid(
        cwd,
        &[
            "target".into(),
            "node_modules".into(),
            ".workstation".into(),
        ],
        workstation_tree_hash::ObjectFormat::Sha1,
    );
    match th {
        Ok(out) => (out.tree_oid, out.file_count as u64),
        Err(_) => (String::new(), 0),
    }
}

pub async fn tree_hash_of(cwd: &Path) -> (String, u64) {
    let Ok(permit) = tree_hash_semaphore().clone().acquire_owned().await else {
        return (String::new(), 0);
    };
    let cwd_owned = cwd.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        tree_hash_of_sync(&cwd_owned)
    })
    .await
    .unwrap_or_else(|_| (String::new(), 0))
}

pub async fn detect_verify_commands_async(cwd: &Path) -> Vec<String> {
    let cwd_owned = cwd.to_path_buf();
    tokio::task::spawn_blocking(move || detect_verify_commands(&cwd_owned))
        .await
        .unwrap_or_default()
}

#[derive(Clone)]
pub struct ProtectedSnapshot {
    pub files: HashMap<String, Option<Vec<u8>>>,
    #[cfg(unix)]
    modes: HashMap<String, u32>,
}

enum ProtectedPathState {
    RegularFile(PathBuf),
    Missing,
    SymlinkViolation(PathBuf),
    TypeViolation(PathBuf),
    Invalid,
}

fn normalized_relative_components(rel: &str) -> Option<Vec<std::ffi::OsString>> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains("..") {
        return None;
    }
    let mut parts = Vec::new();
    for comp in Path::new(rel).components() {
        match comp {
            std::path::Component::CurDir => continue,
            std::path::Component::Normal(p) => parts.push(p.to_os_string()),
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => return None,
        }
    }
    if parts.is_empty() { None } else { Some(parts) }
}

fn inspect_protected_path(canon_cwd: &Path, rel: &str) -> ProtectedPathState {
    let Some(parts) = normalized_relative_components(rel) else {
        return ProtectedPathState::Invalid;
    };
    let mut cur = canon_cwd.to_path_buf();
    let last_idx = parts.len() - 1;
    for (idx, part) in parts.iter().enumerate() {
        cur.push(part);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return ProtectedPathState::SymlinkViolation(cur);
                }
                if idx < last_idx {
                    if !meta.is_dir() {
                        return ProtectedPathState::TypeViolation(cur);
                    }
                } else if !meta.is_file() {
                    return ProtectedPathState::TypeViolation(cur);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return ProtectedPathState::Missing;
            }
            Err(_) => {
                return ProtectedPathState::Invalid;
            }
        }
    }
    match std::fs::canonicalize(&cur) {
        Ok(canon_file) if canon_file.starts_with(canon_cwd) => {
            ProtectedPathState::RegularFile(canon_file)
        }
        _ => ProtectedPathState::Invalid,
    }
}

fn read_regular_nofollow(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(buf)
}

fn write_restored_safely(
    canon_cwd: &Path,
    rel: &str,
    bytes: &[u8],
    #[cfg(unix)] mode: Option<u32>,
) -> std::io::Result<()> {
    use std::io::Write;
    let parts = normalized_relative_components(rel).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid relative path")
    })?;
    let mut parent = canon_cwd.to_path_buf();
    for part in &parts[..parts.len() - 1] {
        parent.push(part);
        if let Ok(meta) = std::fs::symlink_metadata(&parent)
            && (meta.file_type().is_symlink() || !meta.is_dir())
        {
            std::fs::remove_file(&parent)?;
        }
    }
    std::fs::create_dir_all(&parent)?;
    let canon_parent = std::fs::canonicalize(&parent)?;
    if !canon_parent.starts_with(canon_cwd) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "parent directory escapes workspace",
        ));
    }
    let full = canon_parent.join(&parts[parts.len() - 1]);
    if let Ok(meta) = std::fs::symlink_metadata(&full)
        && meta.file_type().is_symlink()
    {
        std::fs::remove_file(&full)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(&full)?;
    file.write_all(bytes)?;
    #[cfg(unix)]
    if let Some(m) = mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&full, std::fs::Permissions::from_mode(m));
    }
    Ok(())
}

pub fn snapshot_protected(cwd: &Path, paths: &[String]) -> ProtectedSnapshot {
    let mut files = HashMap::new();
    #[cfg(unix)]
    let mut modes = HashMap::new();
    let Ok(canon_cwd) = std::fs::canonicalize(cwd) else {
        return ProtectedSnapshot {
            files,
            #[cfg(unix)]
            modes,
        };
    };
    for rel in paths {
        match inspect_protected_path(&canon_cwd, rel) {
            ProtectedPathState::RegularFile(full) => {
                #[cfg(unix)]
                if let Ok(meta) = std::fs::symlink_metadata(&full) {
                    use std::os::unix::fs::PermissionsExt;
                    modes.insert(rel.clone(), meta.permissions().mode());
                }
                let content = read_regular_nofollow(&full).ok();
                files.insert(rel.clone(), content);
            }
            ProtectedPathState::Missing
            | ProtectedPathState::SymlinkViolation(_)
            | ProtectedPathState::TypeViolation(_) => {
                files.insert(rel.clone(), None);
            }
            ProtectedPathState::Invalid => continue,
        }
    }
    ProtectedSnapshot {
        files,
        #[cfg(unix)]
        modes,
    }
}

pub fn check_and_restore_protected(cwd: &Path, snap: &ProtectedSnapshot) -> Vec<String> {
    let mut violations = Vec::new();
    let Ok(canon_cwd) = std::fs::canonicalize(cwd) else {
        return violations;
    };
    for (rel, original) in &snap.files {
        match inspect_protected_path(&canon_cwd, rel) {
            ProtectedPathState::RegularFile(full) => {
                let now = read_regular_nofollow(&full).ok();
                if &now != original {
                    violations.push(rel.clone());
                    match original {
                        Some(bytes) => {
                            let _ = write_restored_safely(
                                &canon_cwd,
                                rel,
                                bytes,
                                #[cfg(unix)]
                                snap.modes.get(rel).copied(),
                            );
                        }
                        None => {
                            let _ = std::fs::remove_file(&full);
                        }
                    }
                }
            }
            ProtectedPathState::Missing => {
                if let Some(bytes) = original {
                    violations.push(rel.clone());
                    let _ = write_restored_safely(
                        &canon_cwd,
                        rel,
                        bytes,
                        #[cfg(unix)]
                        snap.modes.get(rel).copied(),
                    );
                }
            }
            ProtectedPathState::SymlinkViolation(sym_path) => {
                violations.push(rel.clone());
                if sym_path.starts_with(&canon_cwd) {
                    let _ = std::fs::remove_file(&sym_path);
                }
                if let Some(bytes) = original {
                    let _ = write_restored_safely(
                        &canon_cwd,
                        rel,
                        bytes,
                        #[cfg(unix)]
                        snap.modes.get(rel).copied(),
                    );
                }
            }
            ProtectedPathState::TypeViolation(bad_path) => {
                violations.push(rel.clone());
                if bad_path.starts_with(&canon_cwd)
                    && let Ok(meta) = std::fs::symlink_metadata(&bad_path)
                    && !meta.file_type().is_symlink()
                {
                    if meta.is_dir() {
                        let _ = std::fs::remove_dir_all(&bad_path);
                    } else {
                        let _ = std::fs::remove_file(&bad_path);
                    }
                }
                if let Some(bytes) = original {
                    let _ = write_restored_safely(
                        &canon_cwd,
                        rel,
                        bytes,
                        #[cfg(unix)]
                        snap.modes.get(rel).copied(),
                    );
                }
            }
            ProtectedPathState::Invalid => {}
        }
    }
    violations.sort();
    violations
}

pub async fn snapshot_protected_async(cwd: &Path, paths: &[String]) -> ProtectedSnapshot {
    let cwd_owned = cwd.to_path_buf();
    let paths_owned = paths.to_vec();
    tokio::task::spawn_blocking(move || snapshot_protected(&cwd_owned, &paths_owned))
        .await
        .unwrap_or_else(|_| ProtectedSnapshot {
            files: HashMap::new(),
            #[cfg(unix)]
            modes: HashMap::new(),
        })
}

pub async fn check_and_restore_protected_async(
    cwd: &Path,
    snap: &ProtectedSnapshot,
) -> Vec<String> {
    let cwd_owned = cwd.to_path_buf();
    let snap_owned = snap.clone();
    tokio::task::spawn_blocking(move || check_and_restore_protected(&cwd_owned, &snap_owned))
        .await
        .unwrap_or_default()
}

fn resolve_shell_with<F>(exists: F) -> (&'static str, &'static str)
where
    F: Fn(&Path) -> bool,
{
    for &(shell, flag) in &[("/bin/zsh", "-lc"), ("/bin/bash", "-lc"), ("/bin/sh", "-c")] {
        if exists(Path::new(shell)) {
            return (shell, flag);
        }
    }
    ("/bin/sh", "-c")
}

pub fn resolve_shell() -> (&'static str, &'static str) {
    resolve_shell_with(|p| p.is_file())
}

pub async fn run_shell_capture(cmd_str: &str, cwd: &Path, timeout_ms: u64) -> CommandOutcome {
    run_shell_capture_with_cancel(cmd_str, cwd, timeout_ms, None).await
}

pub async fn run_shell_capture_with_cancel(
    cmd_str: &str,
    cwd: &Path,
    timeout_ms: u64,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
) -> CommandOutcome {
    run_shell_capture_with_policy(cmd_str, cwd, timeout_ms, cancel, "A3").await
}

pub async fn run_shell_capture_with_policy(
    cmd_str: &str,
    cwd: &Path,
    timeout_ms: u64,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    autonomy_profile: &str,
) -> CommandOutcome {
    use std::sync::atomic::Ordering;
    let started = std::time::Instant::now();
    let cwd_str = cwd.to_string_lossy();
    let (decision, analysis) =
        crate::policy::evaluate_shell_with_analysis(cmd_str, &cwd_str, autonomy_profile);
    let parse_blocked = !analysis.parse_ok && crate::policy::autonomy_rank(autonomy_profile) < 3;
    if !decision.allowed_without_gate || parse_blocked {
        return CommandOutcome {
            command: cmd_str.to_string(),
            exit_code: 126,
            timed_out: false,
            cancelled: false,
            duration_ms: started.elapsed().as_millis() as i64,
            stdout: String::new(),
            stderr: format!(
                "blocked by shell policy (risk={}, profile={}, parse_ok={}): {}",
                decision.risk_class, autonomy_profile, analysis.parse_ok, decision.reason
            ),
        };
    }
    let (shell, flag) = resolve_shell();
    let mut cmd = Command::new(shell);
    cmd.arg(flag)
        .arg(cmd_str)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0").env("GIT_PAGER", "cat");

    let child_res = cmd.spawn();
    let mut child = match child_res {
        Ok(c) => c,
        Err(e) => {
            return CommandOutcome {
                command: cmd_str.to_string(),
                exit_code: 127,
                timed_out: false,
                cancelled: false,
                duration_ms: started.elapsed().as_millis() as i64,
                stdout: String::new(),
                stderr: format!("spawn failed: {}", e),
            };
        }
    };
    let pgid = child.id().unwrap_or(0) as i32;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let out_buf = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let err_buf = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));

    let mut out_t = {
        let ob = out_buf.clone();
        tokio::spawn(async move {
            let mut tmp = [0u8; 16384];
            loop {
                match out.read(&mut tmp).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut v = ob.lock().await;
                        if v.len() < MAX_CAPTURE_BYTES {
                            let take = n.min(MAX_CAPTURE_BYTES - v.len());
                            v.extend_from_slice(&tmp[..take]);
                        }
                    }
                }
            }
        })
    };
    let mut err_t = {
        let eb = err_buf.clone();
        tokio::spawn(async move {
            let mut tmp = [0u8; 16384];
            loop {
                match err.read(&mut tmp).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut v = eb.lock().await;
                        if v.len() < MAX_CAPTURE_BYTES {
                            let take = n.min(MAX_CAPTURE_BYTES - v.len());
                            v.extend_from_slice(&tmp[..take]);
                        }
                    }
                }
            }
        })
    };

    let mut timed_out = false;
    let mut cancelled = false;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
    let exit_code = loop {
        let is_cancel = cancel
            .as_ref()
            .map(|c| c.load(Ordering::SeqCst))
            .unwrap_or(false);
        if is_cancel {
            cancelled = true;
            #[cfg(unix)]
            if pgid > 0 {
                unsafe {
                    libc::kill(-pgid, libc::SIGKILL);
                }
            }
            let _ = child.kill().await;
            break -9;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            timed_out = true;
            #[cfg(unix)]
            if pgid > 0 {
                unsafe {
                    libc::kill(-pgid, libc::SIGKILL);
                }
            }
            let _ = child.kill().await;
            break -9;
        }
        let remaining = deadline.saturating_duration_since(now);
        let wait_step = if cancel.is_some() {
            remaining.min(Duration::from_millis(10))
        } else {
            remaining
        };
        tokio::select! {
            res = child.wait() => {
                break match res {
                    Ok(st) => st.code().unwrap_or(-1) as i64,
                    Err(_) => -1,
                };
            }
            _ = tokio::time::sleep(wait_step) => {}
        }
    };
    let drain_timeout = if timed_out || cancelled {
        Duration::from_millis(100)
    } else {
        Duration::from_secs(2)
    };
    if tokio::time::timeout(drain_timeout, &mut out_t)
        .await
        .is_err()
    {
        out_t.abort();
    }
    if tokio::time::timeout(drain_timeout, &mut err_t)
        .await
        .is_err()
    {
        err_t.abort();
    }
    let stdout = String::from_utf8_lossy(&out_buf.lock().await).into_owned();
    let mut stderr = String::from_utf8_lossy(&err_buf.lock().await).into_owned();
    if cancelled {
        if !stderr.is_empty() {
            stderr.push('\n');
        }
        stderr.push_str("verification cancelled by user");
    }
    CommandOutcome {
        command: cmd_str.to_string(),
        exit_code,
        timed_out,
        cancelled,
        duration_ms: started.elapsed().as_millis() as i64,
        stdout,
        stderr,
    }
}

pub struct VerificationRunResult {
    pub status: String,
    pub tree_hash: String,
    pub protected_violations: Vec<String>,
    pub log_digest: Value,
    pub signature_hash: String,
    pub full_log: String,
    pub summary: String,
}

pub async fn execute_verification(
    commands: &[String],
    cwd: &Path,
    protected: &ProtectedSnapshot,
    timeout_ms: u64,
) -> VerificationRunResult {
    execute_verification_with_policy(commands, cwd, protected, timeout_ms, None, "A3").await
}

pub async fn execute_verification_with_cancel(
    commands: &[String],
    cwd: &Path,
    protected: &ProtectedSnapshot,
    timeout_ms: u64,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
) -> VerificationRunResult {
    execute_verification_with_policy(commands, cwd, protected, timeout_ms, cancel, "A3").await
}

pub async fn execute_verification_with_policy(
    commands: &[String],
    cwd: &Path,
    protected: &ProtectedSnapshot,
    timeout_ms: u64,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    autonomy_profile: &str,
) -> VerificationRunResult {
    let mut protected_violations = check_and_restore_protected_async(cwd, protected).await;
    let (tree_hash, _) = tree_hash_of(cwd).await;
    let cmds: Vec<String> = if commands.is_empty() {
        detect_verify_commands_async(cwd).await
    } else {
        commands.to_vec()
    };

    let mut all_logs = String::new();
    let mut all_pass = protected_violations.is_empty();
    let mut per_cmd = Vec::new();
    let mut first_failure_summary = String::new();
    let mut cancelled = false;
    let mut run_acc = LogDigestAccumulator::new(DigestLimits::default());

    for c in &cmds {
        if cancel
            .as_ref()
            .map(|f| f.load(std::sync::atomic::Ordering::SeqCst))
            .unwrap_or(false)
        {
            cancelled = true;
            break;
        }
        let r = run_shell_capture_with_policy(c, cwd, timeout_ms, cancel.clone(), autonomy_profile)
            .await;
        if r.cancelled {
            cancelled = true;
        }
        let passed = r.exit_code == 0 && !r.timed_out && !r.cancelled;
        if !passed {
            all_pass = false;
        }
        let header = format!(
            "=== COMMAND: {} (exit={}, timeout={}) ===\n",
            c, r.exit_code, r.timed_out
        );
        let mut cmd_acc = LogDigestAccumulator::new(DigestLimits::default());
        {
            let reader = BufReader::new(std::io::Read::chain(
                std::io::Read::chain(
                    std::io::Read::chain(
                        std::io::Read::chain(
                            Cursor::new(header.as_bytes()),
                            Cursor::new(r.stdout.as_bytes()),
                        ),
                        Cursor::new(b"\n".as_slice()),
                    ),
                    Cursor::new(r.stderr.as_bytes()),
                ),
                Cursor::new(b"\n".as_slice()),
            ));
            cmd_acc.feed_reader(reader);
        }
        let cmd_summary = cmd_acc.summary();
        run_acc.merge(cmd_acc);
        if !passed && !r.cancelled && first_failure_summary.is_empty() {
            first_failure_summary = format!(
                "验收命令 `{}` 失败(exit={}, timeout={}): {}",
                c, r.exit_code, r.timed_out, cmd_summary
            );
        }
        all_logs.push_str(&header);
        all_logs.push_str(&r.stdout);
        all_logs.push('\n');
        all_logs.push_str(&r.stderr);
        all_logs.push('\n');
        per_cmd.push(json!({ "command": c, "exitCode": r.exit_code, "timedOut": r.timed_out, "durationMs": r.duration_ms, "passed": passed, "summary": cmd_summary }));
        if cancelled {
            break;
        }
    }

    for v in check_and_restore_protected_async(cwd, protected).await {
        if !protected_violations.contains(&v) {
            protected_violations.push(v);
        }
    }
    protected_violations.sort();
    if !protected_violations.is_empty() {
        all_pass = false;
    }

    if cancelled {
        return VerificationRunResult {
            status: "cancelled".into(),
            tree_hash,
            protected_violations,
            log_digest: json!({ "summary": "验收已取消", "perCommand": per_cmd }),
            signature_hash: "cancelled".into(),
            full_log: all_logs,
            summary: "验收已被用户取消".into(),
        };
    }

    if cmds.is_empty() {
        return VerificationRunResult {
            status: if all_pass {
                "none_configured".into()
            } else {
                "failed".into()
            },
            tree_hash,
            protected_violations,
            log_digest: json!({ "summary": "未配置独立验收命令", "signatureHash": "none" }),
            signature_hash: "none".into(),
            full_log: String::new(),
            summary: if all_pass {
                "未配置独立验收命令（需要人工补充验收命令或显式确认接受未验证交付）".into()
            } else {
                "检测到受保护文件被修改，已自动还原".into()
            },
        };
    }

    let d = run_acc.finalize();
    let mut fail_tail_for_sig = String::new();
    for line in all_logs
        .lines()
        .rev()
        .take(12)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        if line.contains("AssertionError")
            || line.contains("Error")
            || line.contains("FAIL")
            || line.contains("expected")
            || line.contains("got")
        {
            fail_tail_for_sig.push_str(line);
            fail_tail_for_sig.push('\n');
        }
    }
    if fail_tail_for_sig.is_empty() {
        for l in d.tail.iter() {
            fail_tail_for_sig.push_str(l);
            fail_tail_for_sig.push('\n');
        }
    }
    let signature_hash = if all_pass {
        String::new()
    } else if !protected_violations.is_empty() {
        crate::types::sha256_hex(
            format!("protected-violation:{}", protected_violations.join(",")).as_bytes(),
        )
    } else {
        crate::types::sha256_hex(
            format!("{}{}", signature_cmd_anchor(&cmds), fail_tail_for_sig).as_bytes(),
        )
    };
    let mut d_json = serde_json::to_value(&d).unwrap_or(json!({}));
    if let Some(obj) = d_json.as_object_mut() {
        obj.insert(
            "summary".into(),
            Value::String(if !protected_violations.is_empty() {
                format!(
                    "检测到受保护文件被修改并已还原: {}",
                    protected_violations.join(", ")
                )
            } else if first_failure_summary.is_empty() {
                d.summary.clone()
            } else {
                first_failure_summary.clone()
            }),
        );
        obj.insert(
            "perCommand".into(),
            serde_json::to_value(&per_cmd).unwrap_or(Value::Null),
        );
    }
    let summary = if !protected_violations.is_empty() {
        format!(
            "检测到受保护文件被修改，已自动还原: {}",
            protected_violations.join(", ")
        )
    } else if all_pass {
        format!("{} 条独立验收命令全部通过", cmds.len())
    } else {
        first_failure_summary
    };

    VerificationRunResult {
        status: if all_pass {
            "passed".into()
        } else {
            "failed".into()
        },
        tree_hash,
        protected_violations,
        log_digest: d_json,
        signature_hash,
        full_log: all_logs,
        summary,
    }
}

pub fn write_artifact(
    artifacts_dir: &Path,
    task_id: &str,
    name: &str,
    content: &str,
) -> Option<String> {
    let dir = artifacts_dir.join(task_id);
    std::fs::create_dir_all(&dir).ok()?;
    let path: PathBuf = dir.join(name);
    std::fs::write(&path, content.as_bytes()).ok()?;
    Some(path.to_string_lossy().into_owned())
}

pub async fn write_artifact_async(
    artifacts_dir: &Path,
    task_id: &str,
    name: &str,
    content: &str,
) -> Option<String> {
    let dir = artifacts_dir.join(task_id);
    tokio::fs::create_dir_all(&dir).await.ok()?;
    let path: PathBuf = dir.join(name);
    tokio::fs::write(&path, content.as_bytes()).await.ok()?;
    Some(path.to_string_lossy().into_owned())
}

fn signature_cmd_anchor(cmds: &[String]) -> String {
    cmds.join(" && ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_shell_fallback_order() {
        assert_eq!(
            resolve_shell_with(|p| matches!(
                p.to_str(),
                Some("/bin/zsh" | "/bin/bash" | "/bin/sh")
            )),
            ("/bin/zsh", "-lc")
        );
        assert_eq!(
            resolve_shell_with(|p| matches!(p.to_str(), Some("/bin/bash" | "/bin/sh"))),
            ("/bin/bash", "-lc")
        );
        assert_eq!(
            resolve_shell_with(|p| p == Path::new("/bin/sh")),
            ("/bin/sh", "-c")
        );
        assert_eq!(resolve_shell_with(|_| false), ("/bin/sh", "-c"));
    }

    #[tokio::test]
    async fn run_shell_capture_executes_command_and_captures_exit_code() {
        let dir = tempfile::tempdir().unwrap();

        let ok = run_shell_capture("echo hello-workbench", dir.path(), 5_000).await;
        assert_eq!(ok.exit_code, 0);
        assert!(!ok.timed_out);
        assert!(!ok.cancelled);
        assert_eq!(ok.stdout.trim(), "hello-workbench");

        let fail = run_shell_capture("echo err-msg >&2; exit 42", dir.path(), 5_000).await;
        assert_eq!(fail.exit_code, 42);
        assert!(!fail.timed_out);
        assert!(!fail.cancelled);
        assert!(fail.stderr.contains("err-msg"));
    }

    #[tokio::test]
    async fn run_shell_capture_with_policy_blocks_high_risk_and_unparseable_commands() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("must_not_exist.txt");

        let rm = run_shell_capture_with_policy(
            "rm -rf /tmp/never-run-this",
            dir.path(),
            5_000,
            None,
            "A3",
        )
        .await;
        assert_eq!(rm.exit_code, 126);
        assert!(rm.stderr.contains("blocked by shell policy"));

        let redir_a2 = run_shell_capture_with_policy(
            &format!("echo pwn > {}", marker.to_string_lossy()),
            dir.path(),
            5_000,
            None,
            "A2",
        )
        .await;
        assert_eq!(redir_a2.exit_code, 126);
        assert!(
            !marker.exists(),
            "blocked command must not spawn shell or create files"
        );

        let bad_syntax =
            run_shell_capture_with_policy("echo 'unterminated", dir.path(), 5_000, None, "A3")
                .await;
        assert_eq!(bad_syntax.exit_code, 126);
    }

    #[cfg(unix)]
    #[test]
    fn check_and_restore_protected_unlinks_symlinks_without_modifying_outside_canary() {
        use std::os::unix::fs::symlink;

        let outer = tempfile::tempdir().unwrap();
        let ws = outer.path().join("ws");
        std::fs::create_dir_all(ws.join("scripts")).unwrap();
        let protected_file = ws.join("scripts/verify.sh");
        let original_bytes = b"#!/bin/sh\necho ORIGINAL\n";
        std::fs::write(&protected_file, original_bytes).unwrap();

        let outside_canary = outer.path().join("outside_canary.txt");
        std::fs::write(&outside_canary, "CANARY_INTACT\n").unwrap();

        let snap = snapshot_protected(&ws, &["scripts/verify.sh".into(), "new_dangling.sh".into()]);
        assert_eq!(
            snap.files
                .get("scripts/verify.sh")
                .and_then(|v| v.as_deref()),
            Some(original_bytes.as_slice())
        );

        // Case 1: Replace protected file with symlink to outside canary
        std::fs::remove_file(&protected_file).unwrap();
        symlink(&outside_canary, &protected_file).unwrap();
        // Case 2: Plant a dangling symlink at a protected path that was originally missing
        let dangling = ws.join("new_dangling.sh");
        symlink(outer.path().join("nonexistent_target.txt"), &dangling).unwrap();

        let violations = check_and_restore_protected(&ws, &snap);
        assert_eq!(
            violations,
            vec![
                "new_dangling.sh".to_string(),
                "scripts/verify.sh".to_string()
            ]
        );
        assert_eq!(
            std::fs::read_to_string(&outside_canary).unwrap(),
            "CANARY_INTACT\n",
            "outside canary must never be overwritten through a symlink"
        );
        assert!(
            !std::fs::symlink_metadata(&protected_file)
                .unwrap()
                .file_type()
                .is_symlink(),
            "restored file must be a regular file, not a symlink"
        );
        assert_eq!(std::fs::read(&protected_file).unwrap(), original_bytes);
        assert!(
            std::fs::symlink_metadata(&dangling).is_err(),
            "dangling symlink must be unlinked"
        );

        // Case 3: Replace intermediate directory `scripts/` with a symlink to an outside dir
        let outside_dir = outer.path().join("outside_dir");
        std::fs::create_dir_all(&outside_dir).unwrap();
        let outside_nested_canary = outside_dir.join("verify.sh");
        std::fs::write(&outside_nested_canary, "OUTSIDE_DIR_CANARY\n").unwrap();
        std::fs::remove_dir_all(ws.join("scripts")).unwrap();
        symlink(&outside_dir, ws.join("scripts")).unwrap();

        let violations_dir = check_and_restore_protected(&ws, &snap);
        assert_eq!(violations_dir, vec!["scripts/verify.sh".to_string()]);
        assert_eq!(
            std::fs::read_to_string(&outside_nested_canary).unwrap(),
            "OUTSIDE_DIR_CANARY\n",
            "file inside symlinked outside directory must not be modified"
        );
        assert!(
            !std::fs::symlink_metadata(ws.join("scripts"))
                .unwrap()
                .file_type()
                .is_symlink(),
            "symlinked parent directory must be unlinked and recreated as real directory"
        );
        assert_eq!(std::fs::read(&protected_file).unwrap(), original_bytes);
    }

    #[cfg(unix)]
    #[test]
    fn snapshot_protected_does_not_read_symlink_targets() {
        use std::os::unix::fs::symlink;

        let outer = tempfile::tempdir().unwrap();
        let ws = outer.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let secret = outer.path().join("secret.txt");
        std::fs::write(&secret, "TOP_SECRET").unwrap();
        symlink(&secret, ws.join("verify.sh")).unwrap();

        let snap = snapshot_protected(&ws, &["verify.sh".into()]);
        assert_eq!(snap.files.get("verify.sh"), Some(&None));
    }

    #[test]
    fn extract_script_protected_paths_handles_root_nested_and_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let paths = extract_script_protected_paths(
            &[
                "./verify.sh".into(),
                "././verify.sh".into(),
                "bash scripts/verify.sh && ./verify.sh".into(),
                "/abs/evil.sh".into(),
                ".//etc/passwd.sh".into(),
                "../escape.sh".into(),
                "./../escape2.sh".into(),
            ],
            dir.path(),
        );
        assert_eq!(
            paths,
            vec!["verify.sh".to_string(), "scripts/verify.sh".to_string()]
        );
    }

    #[test]
    fn shell_quote_handles_safe_and_unsafe_inputs() {
        assert_eq!(shell_quote("DemoApp"), "DemoApp");
        assert_eq!(
            shell_quote("/Users/dev/my_app-1.0/gradlew"),
            "/Users/dev/my_app-1.0/gradlew"
        );
        assert_eq!(shell_quote("user@host:8080/path"), "user@host:8080/path");

        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("a;b"), "'a;b'");
        assert_eq!(shell_quote("a|b"), "'a|b'");
        assert_eq!(shell_quote("$(id)"), "'$(id)'");
        assert_eq!(shell_quote("`id`"), "'`id`'");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("a\"b"), "'a\"b'");
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
        assert_eq!(shell_quote("'"), "''\\'''");
        assert_eq!(shell_quote("~/gradlew"), "'~/gradlew'");
        assert_eq!(shell_quote("FOO=bar"), "'FOO=bar'");
    }

    #[test]
    fn detect_verify_commands_quotes_metacharacters_and_skips_invalid_xcode_stems() {
        // Pipe injection in .xcodeproj stem is safely single-quoted
        let pipe_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(pipe_dir.path().join("App|touch canary|echo.xcodeproj")).unwrap();
        let pipe_cmds = detect_verify_commands(pipe_dir.path());
        let expected_pipe = "xcodebuild build -scheme 'App|touch canary|echo' -destination 'generic/platform=iOS Simulator' CODE_SIGNING_ALLOWED=NO";
        assert_eq!(pipe_cmds, vec![expected_pipe.to_string()]);
        let pipe_analysis = workstation_cmd_guard::analyze(&pipe_cmds[0]);
        assert!(pipe_analysis.parse_ok);
        assert_eq!(pipe_analysis.invocations.len(), 1);
        assert_eq!(pipe_analysis.invocations[0].program, "xcodebuild");

        // Semicolon injection in .xcworkspace stem is safely single-quoted
        let semi_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(semi_dir.path().join("App;touch canary.xcworkspace")).unwrap();
        let semi_cmds = detect_verify_commands(semi_dir.path());
        let expected_semi = "xcodebuild build -scheme 'App;touch canary' -destination 'generic/platform=iOS Simulator' CODE_SIGNING_ALLOWED=NO";
        assert_eq!(semi_cmds, vec![expected_semi.to_string()]);
        let semi_analysis = workstation_cmd_guard::analyze(&semi_cmds[0]);
        assert!(semi_analysis.parse_ok);
        assert_eq!(semi_analysis.invocations.len(), 1);
        assert_eq!(semi_analysis.invocations[0].program, "xcodebuild");

        // Empty and flag-like stems are skipped
        let bad_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(bad_dir.path().join(".xcodeproj")).unwrap();
        std::fs::create_dir_all(bad_dir.path().join("-evil.xcworkspace")).unwrap();
        assert!(detect_verify_commands(bad_dir.path()).is_empty());

        // Control characters are rejected by stem validation
        assert!(!is_valid_xcode_scheme_stem(""));
        assert!(!is_valid_xcode_scheme_stem("-flag"));
        assert!(!is_valid_xcode_scheme_stem("App\nEvil"));
        assert!(!is_valid_xcode_scheme_stem("App\rEvil"));
        assert!(!is_valid_xcode_scheme_stem("App\x07Evil"));
        assert!(is_valid_xcode_scheme_stem("DemoApp"));

        // Normal alphanumeric stem remains unquoted
        let ok_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(ok_dir.path().join("DemoApp.xcodeproj")).unwrap();
        assert_eq!(
            detect_verify_commands(ok_dir.path()),
            vec![
                "xcodebuild build -scheme DemoApp -destination 'generic/platform=iOS Simulator' CODE_SIGNING_ALLOWED=NO"
                    .to_string()
            ]
        );
    }

    #[tokio::test]
    async fn shell_quote_prevents_metacharacter_execution_in_shell() {
        let dir = tempfile::tempdir().unwrap();
        let canary = dir.path().join("canary.txt");
        let payload = format!(
            "App|touch {} ; touch {} $(touch {}) 'quoted'",
            canary.display(),
            canary.display(),
            canary.display()
        );
        let cmd = format!("printf '%s' {}", shell_quote(&payload));
        let out = run_shell_capture_with_policy(&cmd, dir.path(), 5_000, None, "A2").await;
        assert_eq!(out.exit_code, 0, "stderr: {}", out.stderr);
        assert_eq!(out.stdout, payload);
        assert!(
            !canary.exists(),
            "quoted metacharacters must not execute side effects"
        );
    }
}
