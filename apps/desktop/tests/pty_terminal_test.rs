use std::time::{Duration, Instant};
use workstation_desktop::pty::{MIN_PTY_COLS, MIN_PTY_ROWS, PtyExitStatus, PtySession};

fn read_until(session: &PtySession, needle: &str, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    let mut acc = Vec::new();
    while Instant::now() < deadline {
        acc.extend_from_slice(&session.drain_output(500));
        let text = String::from_utf8_lossy(&acc).to_string();
        if text.contains(needle) {
            return text;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    String::from_utf8_lossy(&acc).to_string()
}

fn wait_until_stopped(session: &PtySession, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !session.is_running() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    !session.is_running()
}

#[test]
fn pty_shell_executes_commands_and_handles_ctrl_c_and_double_stop() {
    let session = PtySession::spawn_shell("/tmp", 120, 32).expect("spawn pty shell");
    let marker = format!("WORKSTATION_NSH_PTY_{}", std::process::id());
    session.write(format!("echo {marker}\n").as_bytes());
    let out = read_until(&session, &marker, Duration::from_secs(6));
    assert!(
        out.contains(&marker),
        "expected shell echo output containing {marker}, got:\n{out}"
    );

    session.write(b"sleep 30\n");
    std::thread::sleep(Duration::from_millis(300));
    session.write(b"\x03");
    std::thread::sleep(Duration::from_millis(200));
    let marker2 = format!("WORKSTATION_NSH_AFTER_CTRLC_{}", std::process::id());
    session.write(format!("echo {marker2}\n").as_bytes());
    let out2 = read_until(&session, &marker2, Duration::from_secs(6));
    assert!(
        out2.contains(&marker2),
        "shell did not recover after Ctrl-C:\n{out2}"
    );

    session.stop();
    session.stop();
    assert!(!session.is_running());
}

#[test]
fn pty_resize_updates_stty_size_clamps_minimums_and_skips_duplicates() {
    let session = PtySession::spawn_shell("/tmp", 80, 24).expect("spawn pty shell");
    assert_eq!(session.size(), (80, 24));
    assert!(
        !session.resize(80, 24),
        "duplicate resize should be skipped"
    );

    assert!(session.resize(132, 41), "new size should apply TIOCSWINSZ");
    assert_eq!(session.size(), (132, 41));
    std::thread::sleep(Duration::from_millis(120));
    session.write(b"stty size\n");
    let out = read_until(&session, "41 132", Duration::from_secs(6));
    assert!(
        out.contains("41 132"),
        "expected stty size to report '41 132', got:\n{out}"
    );

    assert!(
        session.resize(5, 1),
        "tiny size should clamp to minimum dimensions"
    );
    assert_eq!(session.size(), (MIN_PTY_COLS, MIN_PTY_ROWS));
    assert!(
        !session.resize(MIN_PTY_COLS, MIN_PTY_ROWS),
        "duplicate clamped size should be skipped"
    );

    session.stop();
}

#[test]
fn pty_natural_shell_exit_flips_is_running_and_records_exit_code() {
    let session = PtySession::spawn_shell("/tmp", 90, 24).expect("spawn pty shell");
    assert!(session.is_running());
    session.write(b"exit 7\n");
    assert!(
        wait_until_stopped(&session, Duration::from_secs(6)),
        "expected natural shell exit to mark session as not running"
    );
    assert_eq!(
        session.exit_status(),
        Some(PtyExitStatus::Exited(7)),
        "expected reaped shell exit code 7"
    );
}

#[test]
fn pty_spawn_surfaces_error_for_missing_working_directory() {
    let missing = format!(
        "/tmp/workstation-pty-nonexistent-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let err = match PtySession::spawn_shell(&missing, 80, 24) {
        Ok(session) => {
            session.stop();
            panic!("expected spawn_shell to fail for nonexistent directory {missing}");
        }
        Err(err) => err,
    };
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    assert!(
        err.to_string().contains(&missing),
        "error message should mention missing cwd, got: {err}"
    );
}
