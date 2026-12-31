use std::sync::{Arc, Mutex};

/// Cross-platform notification and Dock badge bridge.
pub trait Notifier: Send + Sync {
    /// Deliver an OS-level notification with an optional system sound name.
    fn notify(&self, title: &str, body: &str, sound: Option<&str>);

    /// Update the application's Dock icon badge count. Passing `0` clears the badge.
    fn set_dock_badge(&self, count: usize);
}

/// Escape an arbitrary UTF-8 string for safe interpolation inside an AppleScript
/// double-quoted string literal.
///
/// Backslashes and double quotes are escaped, and control characters (including
/// newlines/carriage returns/tabs) are flattened to spaces so untrusted task or
/// gate text cannot break AppleScript syntax or inject commands.
pub fn escape_applescript(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' | '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Build an AppleScript `display notification` command with safely escaped inputs.
pub fn build_applescript(title: &str, body: &str, sound: Option<&str>) -> String {
    let esc_title = escape_applescript(title);
    let esc_body = escape_applescript(body);
    match sound.map(str::trim).filter(|s| !s.is_empty()) {
        Some(snd) => {
            let esc_sound = escape_applescript(snd);
            format!(
                "display notification \"{esc_body}\" with title \"{esc_title}\" sound name \"{esc_sound}\""
            )
        }
        None => format!("display notification \"{esc_body}\" with title \"{esc_title}\""),
    }
}

/// Native macOS notifier backed by `osascript` (off the UI thread) and AppKit `NSDockTile`.
#[cfg(target_os = "macos")]
pub struct MacOsNotifier;

#[cfg(target_os = "macos")]
impl Notifier for MacOsNotifier {
    fn notify(&self, title: &str, body: &str, sound: Option<&str>) {
        let script = build_applescript(title, body, sound);
        let _ = std::thread::Builder::new()
            .name("workstation-osascript-notify".into())
            .spawn(move || {
                match std::process::Command::new("osascript")
                    .arg("-e")
                    .arg(&script)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                {
                    Ok(status) if !status.success() => {
                        log::debug!("osascript notification exited with status: {status}");
                    }
                    Err(err) => {
                        log::debug!("failed to spawn osascript notification: {err}");
                    }
                    Ok(_) => {}
                }
            });
    }

    fn set_dock_badge(&self, count: usize) {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSApplication;
        use objc2_foundation::NSString;

        let Some(mtm) = MainThreadMarker::new() else {
            log::debug!("set_dock_badge({count}) skipped off main thread");
            return;
        };
        let tile = NSApplication::sharedApplication(mtm).dockTile();
        if count == 0 {
            tile.setBadgeLabel(None);
        } else {
            let label = NSString::from_str(&count.to_string());
            tile.setBadgeLabel(Some(&label));
        }
        tile.display();
    }
}

/// No-op notifier used on non-macOS targets.
pub struct NoopNotifier;

impl Notifier for NoopNotifier {
    fn notify(&self, _title: &str, _body: &str, _sound: Option<&str>) {}

    fn set_dock_badge(&self, _count: usize) {}
}

/// Returns the platform-appropriate default [`Notifier`].
pub fn default_notifier() -> Arc<dyn Notifier> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(MacOsNotifier)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(NoopNotifier)
    }
}

/// Recorded notification call captured by [`RecordingNotifier`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedNotification {
    pub title: String,
    pub body: String,
    pub sound: Option<String>,
}

/// Thread-safe test recorder implementing [`Notifier`] for unit and headless UI tests.
#[derive(Debug, Default)]
pub struct RecordingNotifier {
    notifications: Mutex<Vec<RecordedNotification>>,
    badges: Mutex<Vec<usize>>,
}

impl RecordingNotifier {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn notifications(&self) -> Vec<RecordedNotification> {
        self.notifications.lock().unwrap().clone()
    }

    pub fn badge_updates(&self) -> Vec<usize> {
        self.badges.lock().unwrap().clone()
    }

    pub fn last_badge(&self) -> Option<usize> {
        self.badges.lock().unwrap().last().copied()
    }

    pub fn clear(&self) {
        self.notifications.lock().unwrap().clear();
        self.badges.lock().unwrap().clear();
    }
}

impl Notifier for RecordingNotifier {
    fn notify(&self, title: &str, body: &str, sound: Option<&str>) {
        self.notifications
            .lock()
            .unwrap()
            .push(RecordedNotification {
                title: title.to_string(),
                body: body.to_string(),
                sound: sound.map(str::to_string),
            });
    }

    fn set_dock_badge(&self, count: usize) {
        self.badges.lock().unwrap().push(count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_applescript_neutralizes_quotes_backslashes_and_newlines() {
        let malicious = "Gate \"rm -rf /\" \\ \n; do shell script \"id\"\r\t\0";
        let escaped = escape_applescript(malicious);
        assert_eq!(
            escaped,
            r#"Gate \"rm -rf /\" \\  ; do shell script \"id\"  "#
        );
        assert!(!escaped.contains('\n'));
        assert!(!escaped.contains('\r'));
        assert!(!escaped.contains('\0'));
    }

    #[test]
    fn build_applescript_formats_with_and_without_sound() {
        let with_sound = build_applescript("待审批门禁", "允许执行 \"xcodebuild\"?", Some("Glass"));
        assert_eq!(
            with_sound,
            r#"display notification "允许执行 \"xcodebuild\"?" with title "待审批门禁" sound name "Glass""#
        );

        let without_sound = build_applescript("任务完成", "全部验收通过", None);
        assert_eq!(
            without_sound,
            r#"display notification "全部验收通过" with title "任务完成""#
        );
    }

    #[test]
    fn recording_notifier_captures_notifications_and_dock_badges() {
        let rec = RecordingNotifier::new();
        rec.notify("Title", "Body", Some("Glass"));
        rec.set_dock_badge(3);
        rec.set_dock_badge(0);

        assert_eq!(
            rec.notifications(),
            vec![RecordedNotification {
                title: "Title".to_string(),
                body: "Body".to_string(),
                sound: Some("Glass".to_string()),
            }]
        );
        assert_eq!(rec.badge_updates(), vec![3, 0]);
        assert_eq!(rec.last_badge(), Some(0));

        rec.clear();
        assert!(rec.notifications().is_empty());
        assert!(rec.badge_updates().is_empty());
    }
}
