use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use wb_log_digest::{digest_text, DigestLimits};

pub const VERIFY_TIMEOUT_MS: u64 = 10 * 60_000;
const MAX_CAPTURE_BYTES: usize = 2 * 1024 * 1024;

pub struct CommandOutcome {
    pub command: String,
    pub exit_code: i64,
    pub timed_out: bool,
    pub duration_ms: i64,
    pub stdout: String,
    pub stderr: String,
}

pub fn detect_verify_commands(cwd: &Path) -> Vec<String> {
    let mut cmds = Vec::new();
    if cwd.join("Cargo.toml").exists() {
        cmds.push("cargo test".to_string());
    }
    if cwd.join("Package.swift").exists() {
        cmds.push("swift test".to_string());
    }
    if cwd.join("go.mod").exists() {
        cmds.push("go test ./...".to_string());
    }
    if cwd.join("package.json").exists() {
        if let Ok(txt) = std::fs::read_to_string(cwd.join("package.json")) {
            if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                if let Some(t) = v.get("scripts").and_then(|s| s.get("test")).and_then(Value::as_str) {
                    if !t.contains("no test specified") {
                        if cwd.join("pnpm-lock.yaml").exists() {
                            cmds.push("pnpm test".to_string());
                        } else if cwd.join("yarn.lock").exists() {
                            cmds.push("yarn test".to_string());
                        } else {
                            cmds.push("npm test".to_string());
                        }
                    }
                }
            }
        }
    }
    if cwd.join("gradlew").exists() && cmds.is_empty() {
        cmds.push("./gradlew testDebugUnitTest".to_string());
    }
    cmds
}

pub fn tree_hash_of(cwd: &Path) -> (String, u64) {
    let th = wb_tree_hash::compute_tree_oid(cwd, &["target".into(), "node_modules".into(), ".workbench".into()], wb_tree_hash::ObjectFormat::Sha1);
    match th {
        Ok(out) => (out.tree_oid, out.file_count as u64),
        Err(_) => (String::new(), 0),
    }
}

pub struct ProtectedSnapshot {
    pub files: HashMap<String, Option<Vec<u8>>>,
}

pub fn snapshot_protected(cwd: &Path, paths: &[String]) -> ProtectedSnapshot {
    let mut files = HashMap::new();
    for rel in paths {
        if rel.contains("..") || rel.starts_with('/') || rel.is_empty() {
            continue;
        }
        let full = cwd.join(rel);
        let content = if full.is_file() { std::fs::read(&full).ok() } else { None };
        files.insert(rel.clone(), content);
    }
    ProtectedSnapshot { files }
}

pub fn check_and_restore_protected(cwd: &Path, snap: &ProtectedSnapshot) -> Vec<String> {
    let mut violations = Vec::new();
    for (rel, original) in &snap.files {
        let full = cwd.join(rel);
        let now: Option<Vec<u8>> = if full.is_file() { std::fs::read(&full).ok() } else { None };
        if &now != original {
            violations.push(rel.clone());
            match original {
                Some(bytes) => {
                    if let Some(parent) = full.parent() { let _ = std::fs::create_dir_all(parent); }
                    let _ = std::fs::write(&full, bytes);
                }
                None => {
                    let _ = std::fs::remove_file(&full);
                }
            }
        }
    }
    violations.sort();
    violations
}

pub async fn run_shell_capture(cmd_str: &str, cwd: &Path, timeout_ms: u64) -> CommandOutcome {
    let started = std::time::Instant::now();
    let mut cmd = Command::new("/bin/zsh");
    cmd.arg("-lc").arg(cmd_str).current_dir(cwd)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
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
                command: cmd_str.to_string(), exit_code: 127, timed_out: false,
                duration_ms: started.elapsed().as_millis() as i64,
                stdout: String::new(), stderr: format!("spawn failed: {}", e),
            };
        }
    };
    let pgid = child.id().unwrap_or(0) as i32;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let out_buf = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let err_buf = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));

    let out_t = {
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
    let err_t = {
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
    let status_res = tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait()).await;
    let exit_code = match status_res {
        Ok(Ok(st)) => st.code().unwrap_or(-1) as i64,
        Ok(Err(_)) => -1,
        Err(_) => {
            timed_out = true;
            #[cfg(unix)]
            unsafe { libc::kill(-pgid, libc::SIGKILL); }
            let _ = child.kill().await;
            -9
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(2), out_t).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), err_t).await;
    let stdout = String::from_utf8_lossy(&out_buf.lock().await).into_owned();
    let stderr = String::from_utf8_lossy(&err_buf.lock().await).into_owned();
    CommandOutcome {
        command: cmd_str.to_string(), exit_code, timed_out,
        duration_ms: started.elapsed().as_millis() as i64, stdout, stderr,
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
    let protected_violations = check_and_restore_protected(cwd, protected);
    let (tree_hash, _) = tree_hash_of(cwd);
    let cmds: Vec<String> = if commands.is_empty() { detect_verify_commands(cwd) } else { commands.to_vec() };

    let mut all_logs = String::new();
    let mut all_pass = protected_violations.is_empty();
    let mut per_cmd = Vec::new();
    let mut first_failure_summary = String::new();

    for c in &cmds {
        let r = run_shell_capture(c, cwd, timeout_ms).await;
        let passed = r.exit_code == 0 && !r.timed_out;
        if !passed { all_pass = false; }
        let combined = format!("$ {}\n{}\n{}\n", c, r.stdout, r.stderr);
        let d = digest_text(&combined, DigestLimits::default());
        if !passed && first_failure_summary.is_empty() {
            first_failure_summary = format!("验收命令 `{}` 失败(exit={}, timeout={}): {}", c, r.exit_code, r.timed_out, d.summary);
        }
        all_logs.push_str(&format!("=== COMMAND: {} (exit={}, timeout={}) ===\n{}\n{}\n", c, r.exit_code, r.timed_out, r.stdout, r.stderr));
        per_cmd.push(json!({ "command": c, "exitCode": r.exit_code, "timedOut": r.timed_out, "durationMs": r.duration_ms, "passed": passed, "summary": d.summary }));
    }

    if cmds.is_empty() {
        return VerificationRunResult {
            status: if all_pass { "none_configured".into() } else { "failed".into() },
            tree_hash,
            protected_violations,
            log_digest: json!({ "summary": "未配置独立验收命令", "signatureHash": "none" }),
            signature_hash: "none".into(),
            full_log: String::new(),
            summary: "未配置独立验收命令（跳过命令级验收）".into(),
        };
    }

    let d = digest_text(&all_logs, DigestLimits::default());
    let mut fail_tail_for_sig = String::new();
    for line in all_logs.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev() {
        if line.contains("AssertionError") || line.contains("Error") || line.contains("FAIL") || line.contains("expected") || line.contains("got") {
            fail_tail_for_sig.push_str(line);
            fail_tail_for_sig.push('\n');
        }
    }
    if fail_tail_for_sig.is_empty() {
        for l in d.tail.iter() { fail_tail_for_sig.push_str(l); fail_tail_for_sig.push('\n'); }
    }
    let signature_hash = if all_pass { String::new() } else { crate::types::sha256_hex(format!("{}{}", signature_cmd_anchor(&cmds), fail_tail_for_sig).as_bytes()) };
    let mut d_json = serde_json::to_value(&d).unwrap_or(json!({}));
    if let Some(obj) = d_json.as_object_mut() {
        obj.insert("summary".into(), Value::String(if first_failure_summary.is_empty() { d.summary.clone() } else { first_failure_summary.clone() }));
        obj.insert("perCommand".into(), serde_json::to_value(&per_cmd).unwrap_or(Value::Null));
    }
    let summary = if !protected_violations.is_empty() {
        format!("检测到受保护文件被修改，已自动还原: {}", protected_violations.join(", "))
    } else if all_pass {
        format!("{} 条独立验收命令全部通过", cmds.len())
    } else {
        first_failure_summary
    };

    VerificationRunResult {
        status: if all_pass { "passed".into() } else { "failed".into() },
        tree_hash,
        protected_violations,
        log_digest: d_json,
        signature_hash,
        full_log: all_logs,
        summary,
    }
}

pub fn write_artifact(artifacts_dir: &Path, task_id: &str, name: &str, content: &str) -> Option<String> {
    let dir = artifacts_dir.join(task_id);
    std::fs::create_dir_all(&dir).ok()?;
    let path: PathBuf = dir.join(name);
    std::fs::write(&path, content.as_bytes()).ok()?;
    Some(path.to_string_lossy().into_owned())
}

fn signature_cmd_anchor(cmds: &[String]) -> String {
    cmds.join(" && ")
}
