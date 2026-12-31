use super::ports::{MobileEnv, SystemCommandRunner, SystemMobileEnv, run_tool_with};
use crate::types::truncate_chars;
use std::path::{Path, PathBuf};

fn find_on_path_with(name: &str, env: &dyn MobileEnv) -> Option<String> {
    env.var("PATH").and_then(|p| {
        p.split(':')
            .map(|d| Path::new(d).join(name))
            .find(|c| env.is_file(c))
            .map(|p| p.to_string_lossy().into_owned())
    })
}

#[derive(Debug, Clone, Default)]
pub struct MobileToolBins {
    pub baguette: Option<String>,
    pub xcrun: Option<String>,
    pub adb: Option<String>,
    pub emulator: Option<String>,
}

impl From<&crate::ServerConfig> for MobileToolBins {
    fn from(cfg: &crate::ServerConfig) -> Self {
        Self {
            baguette: cfg.baguette_bin.clone(),
            xcrun: cfg.xcrun_bin.clone(),
            adb: cfg.adb_bin.clone(),
            emulator: None,
        }
    }
}

impl MobileToolBins {
    pub fn baguette_bin(&self) -> String {
        self.baguette_bin_with(&SystemMobileEnv)
    }

    pub fn xcrun_bin(&self) -> String {
        self.xcrun_bin_with(&SystemMobileEnv)
    }

    pub fn adb_bin(&self) -> String {
        self.adb_bin_with(&SystemMobileEnv)
    }

    pub(super) fn baguette_bin_with(&self, env: &dyn MobileEnv) -> String {
        if let Some(v) = self.baguette.as_deref().filter(|s| !s.trim().is_empty()) {
            return v.to_string();
        }
        baguette_bin_with(env)
    }

    pub(super) fn xcrun_bin_with(&self, env: &dyn MobileEnv) -> String {
        if let Some(v) = self.xcrun.as_deref().filter(|s| !s.trim().is_empty()) {
            return v.to_string();
        }
        xcrun_bin_with(env)
    }

    pub(super) fn adb_bin_with(&self, env: &dyn MobileEnv) -> String {
        if let Some(v) = self.adb.as_deref().filter(|s| !s.trim().is_empty()) {
            return v.to_string();
        }
        adb_bin_with(env)
    }

    pub fn emulator_bin(&self) -> String {
        self.emulator_bin_with(&SystemMobileEnv)
    }

    pub(super) fn emulator_bin_with(&self, env: &dyn MobileEnv) -> String {
        if let Some(v) = self.emulator.as_deref().filter(|s| !s.trim().is_empty()) {
            return v.to_string();
        }
        emulator_bin_with(env)
    }
}

pub fn baguette_bin() -> String {
    baguette_bin_with(&SystemMobileEnv)
}

pub(super) fn baguette_bin_with(env: &dyn MobileEnv) -> String {
    if let Some(v) = env
        .var("WORKSTATION_BAGUETTE_BIN")
        .filter(|s| !s.trim().is_empty())
    {
        return v;
    }
    for p in ["/opt/homebrew/bin/baguette", "/usr/local/bin/baguette"] {
        if env.is_file(Path::new(p)) {
            return p.to_string();
        }
    }
    find_on_path_with("baguette", env).unwrap_or_else(|| "baguette".into())
}

pub(super) fn xcrun_bin_with(env: &dyn MobileEnv) -> String {
    if let Some(v) = env
        .var("WORKSTATION_XCRUN_BIN")
        .filter(|s| !s.trim().is_empty())
    {
        return v;
    }
    if env.is_file(Path::new("/usr/bin/xcrun")) {
        "/usr/bin/xcrun".into()
    } else {
        find_on_path_with("xcrun", env).unwrap_or_else(|| "xcrun".into())
    }
}

pub fn adb_bin() -> String {
    adb_bin_with(&SystemMobileEnv)
}

pub(super) fn adb_bin_with(env: &dyn MobileEnv) -> String {
    if let Some(v) = env
        .var("WORKSTATION_ADB_BIN")
        .filter(|s| !s.trim().is_empty())
    {
        return v;
    }
    if let Some(ah) = env.var("ANDROID_HOME") {
        let p = Path::new(&ah).join("platform-tools/adb");
        if env.is_file(&p) {
            return p.to_string_lossy().into_owned();
        }
    }
    if let Some(home) = env.var("HOME") {
        let p = Path::new(&home).join("Library/Android/sdk/platform-tools/adb");
        if env.is_file(&p) {
            return p.to_string_lossy().into_owned();
        }
    }
    find_on_path_with("adb", env).unwrap_or_else(|| "adb".into())
}

pub(super) fn emulator_bin_with(env: &dyn MobileEnv) -> String {
    if let Some(v) = env
        .var("WORKSTATION_EMULATOR_BIN")
        .filter(|s| !s.trim().is_empty())
    {
        return v;
    }
    if let Some(ah) = env.var("ANDROID_HOME") {
        let p = Path::new(&ah).join("emulator/emulator");
        if env.is_file(&p) {
            return p.to_string_lossy().into_owned();
        }
    }
    if let Some(home) = env.var("HOME") {
        let p = Path::new(&home).join("Library/Android/sdk/emulator/emulator");
        if env.is_file(&p) {
            return p.to_string_lossy().into_owned();
        }
    }
    find_on_path_with("emulator", env).unwrap_or_else(|| "emulator".into())
}

pub(super) fn android_home_with(env: &dyn MobileEnv) -> Option<PathBuf> {
    if let Some(v) = env.var("ANDROID_HOME")
        && env.is_dir(Path::new(&v))
    {
        return Some(PathBuf::from(v));
    }
    env.var("HOME")
        .map(|h| PathBuf::from(h).join("Library/Android/sdk"))
        .filter(|p| env.is_dir(p))
}

pub(crate) async fn run_tool(
    program: &str,
    args: &[String],
    timeout_ms: u64,
) -> (i64, String, String, bool) {
    run_tool_with(&SystemCommandRunner, program, args, timeout_ms).await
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
