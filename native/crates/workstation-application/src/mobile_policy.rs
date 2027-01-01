use workstation_domain::MobileVerifySpec;

pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn resolve_android_keyevent(raw: &str) -> &str {
    let trimmed = raw.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "back" | "escape" | "esc" => "4",
        "home" => "3",
        "enter" | "return" => "66",
        "backspace" | "delete" => "67",
        "power" => "26",
        "menu" => "82",
        _ => trimmed,
    }
}

pub fn validate_android_package_name(pkg: &str) -> Result<(), String> {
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

pub fn validate_android_activity(activity: &str) -> Result<(), String> {
    if activity.is_empty()
        || !activity
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$'))
    {
        return Err(format!("非法 Android activity: '{}'", activity));
    }
    Ok(())
}

pub fn validate_android_keyevent(code: &str) -> Result<(), String> {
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

pub fn validate_android_serial(serial: &str) -> Result<(), String> {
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

pub fn validate_android_avd(avd: &str) -> Result<(), String> {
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

pub fn validate_ios_udid(udid: &str) -> Result<(), String> {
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

pub fn validate_no_leading_dash(field: &str, value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.starts_with('-')
        || value.trim_start().starts_with('-')
        || value.chars().any(|c| c.is_control())
    {
        return Err(format!("非法 {}: '{}'", field, value));
    }
    Ok(())
}

pub fn validate_bundle_id(bundle_id: &str) -> Result<(), String> {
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

pub fn format_adb_input_text(text: &str) -> Result<String, String> {
    if text.chars().any(|c| c.is_control()) {
        return Err("Android input text 不允许包含控制字符".into());
    }
    let encoded = text.replace('%', "%25").replace(' ', "%s");
    Ok(shell_quote(&encoded))
}

pub fn validate_mobile_spec(spec: &MobileVerifySpec) -> Result<(), String> {
    let is_android = spec.platform.to_lowercase().starts_with("android");

    if let Some(ap) = spec.app_path.as_deref().filter(|s| !s.is_empty()) {
        validate_no_leading_dash("appPath", ap)?;
    }
    if let Some(ap) = spec.apk_path.as_deref().filter(|s| !s.is_empty()) {
        validate_no_leading_dash("apkPath", ap)?;
    }
    if let Some(bid) = spec.bundle_id.as_deref().filter(|s| !s.is_empty()) {
        validate_bundle_id(bid)?;
    }

    if is_android {
        if let Some(raw_dev) = spec
            .device_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(s) = raw_dev.strip_prefix("android:") {
                validate_android_serial(s)?;
            } else if let Some(a) = raw_dev.strip_prefix("avd:") {
                validate_android_avd(a)?;
            } else {
                validate_android_serial(raw_dev)?;
            }
        }
        if let Some(raw_avd) = spec
            .avd_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let a = raw_avd.strip_prefix("avd:").unwrap_or(raw_avd);
            validate_android_avd(a)?;
        }
        if let Some(pkg) = spec.package_name.as_deref().filter(|s| !s.is_empty()) {
            validate_android_package_name(pkg)?;
        }
        if let Some(act) = spec.activity.as_deref().filter(|s| !s.is_empty()) {
            validate_android_activity(act)?;
        }
        for st in &spec.steps {
            match st.action.as_str() {
                "type_text" | "fill" => {
                    if let Some(t) = st.text.as_deref() {
                        format_adb_input_text(t)?;
                    }
                }
                "key" | "press_button" => {
                    let k = st
                        .text
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .or(st.label.as_deref())
                        .unwrap_or("back");
                    let code = resolve_android_keyevent(k);
                    validate_android_keyevent(code)?;
                }
                _ => {}
            }
        }
    } else if let Some(raw_dev) = spec
        .device_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_no_leading_dash("deviceId", raw_dev)?;
    }

    Ok(())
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
            shell_quote("/tmp/dir's/gradlew"),
            "'/tmp/dir'\\''s/gradlew'"
        );
    }

    #[test]
    fn android_package_and_activity_validators_enforce_safe_charset() {
        assert!(validate_android_package_name("com.example.app").is_ok());
        assert!(validate_android_package_name("com.example_1.my_app2").is_ok());
        assert!(validate_android_package_name("single").is_err());
        assert!(validate_android_package_name("com.example;id").is_err());
        assert!(validate_android_package_name("1com.example").is_err());

        assert!(validate_android_activity(".MainActivity").is_ok());
        assert!(validate_android_activity("com.example.Main$Inner").is_ok());
        assert!(validate_android_activity("").is_err());
        assert!(validate_android_activity("Main;id").is_err());
    }

    #[test]
    fn android_keyevent_and_adb_input_text_reject_injection() {
        assert_eq!(resolve_android_keyevent("back"), "4");
        assert_eq!(resolve_android_keyevent("ENTER"), "66");
        assert!(validate_android_keyevent("4").is_ok());
        assert!(validate_android_keyevent("KEYCODE_HOME").is_ok());
        assert!(validate_android_keyevent("4;id").is_err());
        assert!(validate_android_keyevent("KEYCODE_bad").is_err());

        assert_eq!(
            format_adb_input_text("hello world").unwrap(),
            "'hello%sworld'"
        );
        assert_eq!(format_adb_input_text("100%").unwrap(), "'100%25'");
        assert!(format_adb_input_text("line1\nline2").is_err());
    }
}
