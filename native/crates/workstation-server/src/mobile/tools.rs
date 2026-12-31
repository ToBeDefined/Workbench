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

pub(super) fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub(super) fn validate_android_package_name(pkg: &str) -> Result<(), String> {
    let mut parts = pkg.split('.');
    let Some(first) = parts.next() else {
        return Err("Android packageName 不能为空".into());
    };
    let mut first_chars = first.chars();
    let Some(c0) = first_chars.next() else {
        return Err(format!("非法 Android packageName: '{}'", pkg));
    };
    if !c0.is_ascii_alphabetic() || !first_chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("非法 Android packageName: '{}'", pkg));
    }
    let mut has_dot = false;
    for seg in parts {
        has_dot = true;
        if seg.is_empty() || !seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("非法 Android packageName: '{}'", pkg));
        }
    }
    if !has_dot {
        return Err(format!("非法 Android packageName: '{}'", pkg));
    }
    Ok(())
}

pub(super) fn validate_android_activity(activity: &str) -> Result<(), String> {
    if activity.is_empty()
        || !activity
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$'))
    {
        return Err(format!("非法 Android activity: '{}'", activity));
    }
    Ok(())
}

pub(super) fn validate_android_keyevent(code: &str) -> Result<(), String> {
    if !code.is_empty() && code.chars().all(|c| c.is_ascii_digit()) {
        return Ok(());
    }
    if let Some(rest) = code.strip_prefix("KEYCODE_")
        && !rest.is_empty()
        && rest
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        return Ok(());
    }
    Err(format!(
        "非法 Android keyevent '{}'（仅允许数字 keycode 或 KEYCODE_[A-Z0-9_]+）",
        code
    ))
}

pub(super) fn validate_android_serial(serial: &str) -> Result<(), String> {
    if serial.is_empty()
        || serial.starts_with('-')
        || !serial
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
    {
        return Err(format!("非法 Android 设备 serial: '{}'", serial));
    }
    Ok(())
}

pub(super) fn validate_android_avd(avd: &str) -> Result<(), String> {
    if avd.is_empty()
        || avd.starts_with('-')
        || !avd
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!("非法 Android AVD 名称: '{}'", avd));
    }
    Ok(())
}

pub(super) fn validate_ios_udid(udid: &str) -> Result<(), String> {
    if udid.is_empty()
        || udid.starts_with('-')
        || !udid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!("非法 iOS 模拟器 UDID: '{}'", udid));
    }
    Ok(())
}

pub(super) fn validate_no_leading_dash(field: &str, value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.starts_with('-')
        || value.trim_start().starts_with('-')
        || value.chars().any(|c| c.is_control())
    {
        return Err(format!("非法 {}: '{}'", field, value));
    }
    Ok(())
}

pub(super) fn validate_bundle_id(bundle_id: &str) -> Result<(), String> {
    if bundle_id.is_empty()
        || bundle_id.starts_with('-')
        || !bundle_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!("非法 iOS bundleId: '{}'", bundle_id));
    }
    Ok(())
}

pub(super) fn format_adb_input_text(text: &str) -> Result<String, String> {
    if text.chars().any(|c| c.is_control()) {
        return Err("Android input text 不允许包含控制字符".into());
    }
    let encoded = text.replace('%', "%25").replace(' ', "%s");
    Ok(shell_quote(&encoded))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quote_always_single_quotes_and_escapes_apostrophes() {
        assert_eq!(shell_quote("simple"), "'simple'");
        assert_eq!(shell_quote("hello world"), "'hello world'");
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
        assert_eq!(
            shell_quote(";id|$(whoami)`uname`"),
            "';id|$(whoami)`uname`'"
        );
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn android_package_name_allowlist() {
        assert!(validate_android_package_name("com.example.app").is_ok());
        assert!(validate_android_package_name("com.example_1.app2").is_ok());
        assert!(validate_android_package_name("com.3m.mobile").is_ok());

        for bad in [
            "",
            "single",
            "com.",
            ".com.app",
            "com..app",
            "1com.app",
            "-com.app",
            "com.example.app;id",
            "com.example.app|cat",
            "com.example.app&id",
            "com.example.$(id)",
            "com.example.`id`",
            "com.example.app\nid",
            "com.example.app -n foo",
        ] {
            assert!(
                validate_android_package_name(bad).is_err(),
                "expected invalid package_name: {:?}",
                bad
            );
        }
    }

    #[test]
    fn android_activity_allowlist() {
        assert!(validate_android_activity(".MainActivity").is_ok());
        assert!(validate_android_activity("com.example.MainActivity").is_ok());
        assert!(validate_android_activity("com.example.Outer$Inner").is_ok());

        for bad in [
            "",
            "-n",
            ".Main;id",
            ".Main|cat",
            ".Main&id",
            ".Main$(id)",
            ".Main`id`",
            ".Main\nid",
            ".Main Activity",
            "com.example/Main",
        ] {
            assert!(
                validate_android_activity(bad).is_err(),
                "expected invalid activity: {:?}",
                bad
            );
        }
    }

    #[test]
    fn android_keyevent_allowlist() {
        assert!(validate_android_keyevent("4").is_ok());
        assert!(validate_android_keyevent("66").is_ok());
        assert!(validate_android_keyevent("KEYCODE_HOME").is_ok());
        assert!(validate_android_keyevent("KEYCODE_DPAD_DOWN").is_ok());
        assert!(validate_android_keyevent("KEYCODE_0").is_ok());

        for bad in [
            "",
            "-1",
            "KEYCODE_",
            "keycode_home",
            "4;id",
            "4|cat",
            "4&id",
            "$(id)",
            "`id`",
            "4\nid",
            "KEYCODE_HOME;id",
            "--help",
        ] {
            assert!(
                validate_android_keyevent(bad).is_err(),
                "expected invalid keyevent: {:?}",
                bad
            );
        }
    }

    #[test]
    fn device_identifier_validators() {
        assert!(validate_android_serial("emulator-5554").is_ok());
        assert!(validate_android_serial("127.0.0.1:5555").is_ok());
        assert!(validate_android_serial("R58M12345AB").is_ok());

        for bad in [
            "",
            "-H",
            "--help",
            "-s",
            "emulator 5554",
            "emulator-5554;id",
            "emulator-5554\n",
        ] {
            assert!(
                validate_android_serial(bad).is_err(),
                "expected invalid serial: {:?}",
                bad
            );
        }

        assert!(validate_android_avd("Pixel_7_API_34").is_ok());
        assert!(validate_android_avd("Pixel.8-API35").is_ok());
        for bad in ["", "-H", "--help", "Pixel 7", "Pixel:7", "Pixel;id"] {
            assert!(
                validate_android_avd(bad).is_err(),
                "expected invalid avd: {:?}",
                bad
            );
        }

        assert!(validate_ios_udid("UDID-SHUT-1").is_ok());
        assert!(validate_ios_udid("A1B2C3D4-E5F6-7890-ABCD-EF1234567890").is_ok());
        for bad in ["", "-H", "--help", "UDID 1", "UDID;id", "UDID\n"] {
            assert!(
                validate_ios_udid(bad).is_err(),
                "expected invalid udid: {:?}",
                bad
            );
        }
    }

    #[test]
    fn format_adb_input_text_quotes_metacharacters_and_rejects_control_chars() {
        assert_eq!(
            format_adb_input_text("hello world").unwrap(),
            "'hello%sworld'"
        );
        assert_eq!(format_adb_input_text("50% off").unwrap(), "'50%25%soff'");
        assert_eq!(
            format_adb_input_text("a;id|cat&$(whoami)`uname`'q'\"d\"").unwrap(),
            "'a;id|cat&$(whoami)`uname`'\\''q'\\''\"d\"'"
        );
        assert!(format_adb_input_text("line1\nline2").is_err());
        assert!(format_adb_input_text("line1\rline2").is_err());
        assert!(format_adb_input_text("nul\0byte").is_err());
    }

    #[test]
    fn no_leading_dash_and_bundle_id_validators() {
        assert!(validate_no_leading_dash("apkPath", "/tmp/app-debug.apk").is_ok());
        assert!(validate_no_leading_dash("apkPath", "app/build/outputs/app.apk").is_ok());
        assert!(validate_no_leading_dash("apkPath", "-r").is_err());
        assert!(validate_no_leading_dash("apkPath", "--help").is_err());
        assert!(validate_no_leading_dash("apkPath", " -r").is_err());
        assert!(validate_no_leading_dash("apkPath", "/tmp/a\nb.apk").is_err());

        assert!(validate_bundle_id("com.example.my-app").is_ok());
        assert!(validate_bundle_id("-H").is_err());
        assert!(validate_bundle_id("--help").is_err());
        assert!(validate_bundle_id("com.example.app;id").is_err());
    }
}
