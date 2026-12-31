use std::time::{Duration, Instant};
use workstation_desktop::pty::{MIN_PTY_COLS, MIN_PTY_ROWS, PtyEvent, PtyExitStatus, PtySession};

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

#[test]
fn pty_stop_is_non_blocking_even_when_shell_traps_sighup_and_leaves_no_zombies() {
    let session = PtySession::spawn_shell("/tmp", 80, 24).expect("spawn pty shell");
    let pid = session.child_pid();
    let ready = format!("WORKSTATION_TRAP_READY_{}", std::process::id());
    session.write(format!("trap '' HUP; echo {ready}\n").as_bytes());
    let out = read_until(&session, &ready, Duration::from_secs(6));
    assert!(
        out.contains(&ready),
        "expected trap readiness marker {ready}, got:\n{out}"
    );

    let start = Instant::now();
    session.stop();
    let stop_elapsed = start.elapsed();

    assert!(
        stop_elapsed < Duration::from_millis(5),
        "PtySession::stop must be non-blocking (<5ms), took {stop_elapsed:?}"
    );
    assert!(!session.is_running());
    assert_eq!(session.exit_status(), Some(PtyExitStatus::Stopped));

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let mut status: libc::c_int = 0;
        let res = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if res < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "child pid {pid} was not reaped in background (waitpid returned {res})"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn pty_async_event_channel_delivers_output_and_exit_immediately() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("build tokio runtime");

    rt.block_on(async {
        let session = PtySession::spawn_shell("/tmp", 100, 30).expect("spawn pty shell");
        let mut rx = session
            .take_event_rx()
            .expect("first take_event_rx should succeed");
        assert!(
            session.take_event_rx().is_none(),
            "second take_event_rx should return None"
        );

        tokio::time::sleep(Duration::from_millis(150)).await;
        while rx.try_recv().is_ok() {}

        let marker = format!("WORKSTATION_ASYNC_ECHO_{}", std::process::id());
        let t0 = Instant::now();
        session.write(format!("echo {marker}\n").as_bytes());
        let mut acc = Vec::new();
        loop {
            match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
                Ok(Some(PtyEvent::Output(chunk))) => {
                    acc.extend_from_slice(&chunk);
                    while let Ok(PtyEvent::Output(more)) = rx.try_recv() {
                        acc.extend_from_slice(&more);
                    }
                    if String::from_utf8_lossy(&acc).contains(&marker) {
                        break;
                    }
                }
                other => panic!("expected PtyEvent::Output containing {marker}, got {other:?}"),
            }
        }
        let delivery_latency = t0.elapsed();
        assert!(
            delivery_latency < Duration::from_millis(500),
            "expected event-driven output delivery without polling, took {delivery_latency:?}"
        );

        session.write(b"exit 9\n");
        let exit_status = loop {
            match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
                Ok(Some(PtyEvent::Output(_))) => continue,
                Ok(Some(PtyEvent::Exited(status))) => break status,
                other => panic!("expected PtyEvent::Exited(9), got {other:?}"),
            }
        };
        assert_eq!(exit_status, PtyExitStatus::Exited(9));
        assert!(!session.is_running());
        assert_eq!(session.exit_status(), Some(PtyExitStatus::Exited(9)));
    });
}

#[cfg(target_os = "linux")]
#[test]
fn pty_idle_readers_have_zero_wakeups() {
    use std::collections::HashMap;

    fn reader_voluntary_ctxt_switches_by_tid() -> HashMap<String, u64> {
        let mut by_tid = HashMap::new();
        let Ok(entries) = std::fs::read_dir("/proc/self/task") else {
            return by_tid;
        };
        for entry in entries.flatten() {
            let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) else {
                continue;
            };
            if comm.trim().starts_with("workstation-pty")
                && let Ok(status) = std::fs::read_to_string(entry.path().join("status"))
            {
                for line in status.lines() {
                    if let Some(rest) = line.strip_prefix("voluntary_ctxt_switches:")
                        && let Ok(val) = rest.trim().parse::<u64>()
                    {
                        let tid = entry.file_name().to_string_lossy().to_string();
                        by_tid.insert(tid, val);
                    }
                }
            }
        }
        by_tid
    }

    let s1 = PtySession::spawn_shell("/tmp", 80, 24).expect("spawn first idle shell");
    let s2 = PtySession::spawn_shell("/tmp", 80, 24).expect("spawn second idle shell");
    std::thread::sleep(Duration::from_millis(300));
    let _ = s1.drain_output(500);
    let _ = s2.drain_output(500);

    let before = reader_voluntary_ctxt_switches_by_tid();
    std::thread::sleep(Duration::from_millis(500));
    let after = reader_voluntary_ctxt_switches_by_tid();

    s1.stop();
    s2.stop();

    let zero_wakeup_threads = before
        .iter()
        .filter(|(tid, before_val)| after.get(*tid) == Some(*before_val))
        .count();

    assert!(
        zero_wakeup_threads >= 2,
        "expected at least 2 idle PTY reader threads with 0 voluntary context switches, found {zero_wakeup_threads} (before={before:?}, after={after:?})"
    );
}
