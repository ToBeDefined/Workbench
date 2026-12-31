use std::time::{Duration, Instant};
use workstation_desktop::pty::PtySession;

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
