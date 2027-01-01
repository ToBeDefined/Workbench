use super::ports::{SystemCommandRunner, SystemMobileEnv, run_tool_with};
use std::path::{Path, PathBuf};
pub(super) use workstation_application::mobile_policy::{
    format_adb_input_text, shell_quote, validate_android_activity, validate_android_avd,
    validate_android_keyevent, validate_android_package_name, validate_android_serial,
    validate_bundle_id, validate_ios_udid, validate_no_leading_dash,
};
use workstation_application::ports::{MobileEnv, MobileToolBins};
use workstation_domain::model::truncate_chars;

fn find_on_path_with(name: &str, env: &dyn MobileEnv) -> Option<String> {
    env.var("PATH").and_then(|p| {
        p.split(':')
            .map(|d| Path::new(d).join(name))
            .find(|c| env.is_file(c))
            .map(|p| p.to_string_lossy().into_owned())
    })
}

pub trait MobileToolBinsExt {
    fn baguette_bin(&self) -> String;
    fn xcrun_bin(&self) -> String;
    fn adb_bin(&self) -> String;
    fn emulator_bin(&self) -> String;
    fn baguette_bin_with(&self, env: &dyn MobileEnv) -> String;
    fn xcrun_bin_with(&self, env: &dyn MobileEnv) -> String;
    fn adb_bin_with(&self, env: &dyn MobileEnv) -> String;
    fn emulator_bin_with(&self, env: &dyn MobileEnv) -> String;
}

impl MobileToolBinsExt for MobileToolBins {
    fn baguette_bin(&self) -> String {
        self.baguette_bin_with(&SystemMobileEnv)
    }

    fn xcrun_bin(&self) -> String {
        self.xcrun_bin_with(&SystemMobileEnv)
    }

    fn adb_bin(&self) -> String {
        self.adb_bin_with(&SystemMobileEnv)
    }

    fn baguette_bin_with(&self, env: &dyn MobileEnv) -> String {
        if let Some(v) = self.baguette.as_deref().filter(|s| !s.trim().is_empty()) {
            return v.to_string();
        }
        baguette_bin_with(env)
    }

    fn xcrun_bin_with(&self, env: &dyn MobileEnv) -> String {
        if let Some(v) = self.xcrun.as_deref().filter(|s| !s.trim().is_empty()) {
            return v.to_string();
        }
        xcrun_bin_with(env)
    }

    fn adb_bin_with(&self, env: &dyn MobileEnv) -> String {
        if let Some(v) = self.adb.as_deref().filter(|s| !s.trim().is_empty()) {
            return v.to_string();
        }
        adb_bin_with(env)
    }

    fn emulator_bin(&self) -> String {
        self.emulator_bin_with(&SystemMobileEnv)
    }

    fn emulator_bin_with(&self, env: &dyn MobileEnv) -> String {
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

pub async fn run_tool(
    program: &str,
    args: &[String],
    timeout_ms: u64,
) -> (i64, String, String, bool) {
    run_tool_with(
        &SystemCommandRunner::without_shell(),
        program,
        args,
        timeout_ms,
    )
    .await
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
        assert_eq!(
            shell_quote("/tmp/workspace/gradlew"),
            "'/tmp/workspace/gradlew'"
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
