use crate::types::truncate_chars;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;

fn find_on_path(name: &str) -> Option<String> {
    std::env::var("PATH").ok().and_then(|p| {
        p.split(':')
            .map(|d| Path::new(d).join(name))
            .find(|c| c.is_file())
            .map(|p| p.to_string_lossy().into_owned())
    })
}

#[derive(Debug, Clone, Default)]
pub struct MobileToolBins {
    pub baguette: Option<String>,
    pub xcrun: Option<String>,
    pub adb: Option<String>,
}

impl From<&crate::ServerConfig> for MobileToolBins {
    fn from(cfg: &crate::ServerConfig) -> Self {
        Self {
            baguette: cfg.baguette_bin.clone(),
            xcrun: cfg.xcrun_bin.clone(),
            adb: cfg.adb_bin.clone(),
        }
    }
}

impl MobileToolBins {
    pub fn baguette_bin(&self) -> String {
        if let Some(v) = self.baguette.as_deref().filter(|s| !s.trim().is_empty()) {
            return v.to_string();
        }
        baguette_bin()
    }

    pub fn xcrun_bin(&self) -> String {
        if let Some(v) = self.xcrun.as_deref().filter(|s| !s.trim().is_empty()) {
            return v.to_string();
        }
        xcrun_bin()
    }

    pub fn adb_bin(&self) -> String {
        if let Some(v) = self.adb.as_deref().filter(|s| !s.trim().is_empty()) {
            return v.to_string();
        }
        adb_bin()
    }
}

pub fn baguette_bin() -> String {
    if let Ok(v) = std::env::var("WORKSTATION_BAGUETTE_BIN")
        && !v.trim().is_empty()
    {
        return v;
    }
    for p in ["/opt/homebrew/bin/baguette", "/usr/local/bin/baguette"] {
        if Path::new(p).is_file() {
            return p.to_string();
        }
    }
    find_on_path("baguette").unwrap_or_else(|| "baguette".into())
}

pub(super) fn xcrun_bin() -> String {
    if let Ok(v) = std::env::var("WORKSTATION_XCRUN_BIN")
        && !v.trim().is_empty()
    {
        return v;
    }
    if Path::new("/usr/bin/xcrun").is_file() {
        "/usr/bin/xcrun".into()
    } else {
        find_on_path("xcrun").unwrap_or_else(|| "xcrun".into())
    }
}

pub fn adb_bin() -> String {
    if let Ok(v) = std::env::var("WORKSTATION_ADB_BIN")
        && !v.trim().is_empty()
    {
        return v;
    }
    if let Ok(ah) = std::env::var("ANDROID_HOME") {
        let p = Path::new(&ah).join("platform-tools/adb");
        if p.is_file() {
            return p.to_string_lossy().into_owned();
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let p = Path::new(&home).join("Library/Android/sdk/platform-tools/adb");
        if p.is_file() {
            return p.to_string_lossy().into_owned();
        }
    }
    find_on_path("adb").unwrap_or_else(|| "adb".into())
}

pub(super) fn emulator_bin() -> String {
    if let Ok(v) = std::env::var("WORKSTATION_EMULATOR_BIN")
        && !v.trim().is_empty()
    {
        return v;
    }
    if let Ok(ah) = std::env::var("ANDROID_HOME") {
        let p = Path::new(&ah).join("emulator/emulator");
        if p.is_file() {
            return p.to_string_lossy().into_owned();
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let p = Path::new(&home).join("Library/Android/sdk/emulator/emulator");
        if p.is_file() {
            return p.to_string_lossy().into_owned();
        }
    }
    find_on_path("emulator").unwrap_or_else(|| "emulator".into())
}

pub(super) fn android_home() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("ANDROID_HOME")
        && Path::new(&v).is_dir()
    {
        return Some(PathBuf::from(v));
    }
    std::env::var("HOME")
        .ok()
        .map(|h| PathBuf::from(h).join("Library/Android/sdk"))
        .filter(|p| p.is_dir())
}

#[cfg(unix)]
struct ProcessGroupGuard {
    pgid: Option<i32>,
}

#[cfg(unix)]
impl ProcessGroupGuard {
    fn new(pgid: i32) -> Self {
        Self {
            pgid: (pgid > 0).then_some(pgid),
        }
    }

    fn kill_now(&mut self) {
        if let Some(pgid) = self.pgid.take() {
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }

    fn disarm(&mut self) {
        self.pgid = None;
    }
}

#[cfg(unix)]
impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

pub(super) async fn run_tool_raw(
    program: &str,
    args: &[String],
    timeout_ms: u64,
    cwd: Option<&Path>,
) -> (i64, Vec<u8>, String, bool) {
    let mut cmd = Command::new(program);
    cmd.args(args);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    cmd.kill_on_drop(true);
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return (
                -1,
                Vec::new(),
                format!("spawn {} failed: {}", program, e),
                false,
            );
        }
    };
    #[cfg(unix)]
    let mut pg_guard = ProcessGroupGuard::new(child.id().unwrap_or(0) as i32);
    let out_pipe = child.stdout.take().unwrap();
    let err_pipe = child.stderr.take().unwrap();
    let (otx, mut orx) = tokio::sync::oneshot::channel::<Vec<u8>>();
    let (etx, mut erx) = tokio::sync::oneshot::channel::<String>();
    let out_task = tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut r = out_pipe;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 32768];
        loop {
            match r.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if buf.len() < 32 * 1024 * 1024 {
                        buf.extend_from_slice(&chunk[..n.min(32 * 1024 * 1024 - buf.len())]);
                    }
                }
            }
        }
        let _ = otx.send(buf);
    });
    let err_task = tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut r = err_pipe;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 16384];
        loop {
            match r.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if buf.len() < 512 * 1024 {
                        buf.extend_from_slice(&chunk[..n.min(512 * 1024 - buf.len())]);
                    }
                }
            }
        }
        let _ = etx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    let st = tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait()).await;
    match st {
        Ok(Ok(s)) => {
            #[cfg(unix)]
            pg_guard.disarm();
            let out = tokio::time::timeout(Duration::from_secs(2), &mut orx)
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            let err = tokio::time::timeout(Duration::from_secs(2), &mut erx)
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            out_task.abort();
            err_task.abort();
            (s.code().unwrap_or(-1) as i64, out, err, false)
        }
        _ => {
            #[cfg(unix)]
            pg_guard.kill_now();
            let _ = child.kill().await;
            out_task.abort();
            err_task.abort();
            (
                -9,
                Vec::new(),
                format!("command timed out after {}ms", timeout_ms),
                true,
            )
        }
    }
}

pub(crate) async fn run_tool(
    program: &str,
    args: &[String],
    timeout_ms: u64,
) -> (i64, String, String, bool) {
    let (c, o, e, to) = run_tool_raw(program, args, timeout_ms, None).await;
    (c, String::from_utf8_lossy(&o).into_owned(), e, to)
}

pub(super) fn svec(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}
pub(super) fn i_str(v: f64) -> String {
    format!("{}", v.round() as i64)
}

pub(super) fn png_ok(path: &Path) -> bool {
    std::fs::read(path)
        .map(|b| b.len() >= 64 && b.starts_with(&[0x89, b'P', b'N', b'G']))
        .unwrap_or(false)
}

pub(super) fn safe_name(s: &str) -> String {
    let clean: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    truncate_chars(&clean, 40)
}

pub(super) use crate::verify::shell_quote;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quote_wraps_shell_metacharacters_and_empty_strings() {
        assert_eq!(shell_quote(""), "''");
        assert_eq!(
            shell_quote("/tmp/workspace/gradlew"),
            "/tmp/workspace/gradlew"
        );
        assert_eq!(
            shell_quote("/tmp/dir;touch_pwn/gradlew"),
            "'/tmp/dir;touch_pwn/gradlew'"
        );
        assert_eq!(
            shell_quote("/tmp/dir|cat/gradlew"),
            "'/tmp/dir|cat/gradlew'"
        );
        assert_eq!(shell_quote("/tmp/$(id)/gradlew"), "'/tmp/$(id)/gradlew'");
        assert_eq!(shell_quote("/tmp/`id`/gradlew"), "'/tmp/`id`/gradlew'");
        assert_eq!(shell_quote("/tmp/it's/gradlew"), "'/tmp/it'\\''s/gradlew'");
        assert_eq!(
            shell_quote("/tmp/my \"app\"/gradlew"),
            "'/tmp/my \"app\"/gradlew'"
        );
    }
}
