use crate::clock::SystemClock;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::process::Command;
use workstation_application::Clock;
use workstation_application::ports::{
    CommandOutcome, MobileClock, MobileCommandRunner, MobileEnv, MobileShellRunner, PortFuture,
    ToolRawOutput, ToolTextOutput,
};

pub(super) async fn run_tool_with(
    runner: &dyn MobileCommandRunner,
    program: &str,
    args: &[String],
    timeout_ms: u64,
) -> ToolTextOutput {
    let (c, o, e, to) = runner.run_tool_raw(program, args, timeout_ms, None).await;
    (c, String::from_utf8_lossy(&o).into_owned(), e, to)
}

/// Bundled runtime dependencies for mobile orchestration.
#[derive(Clone)]
pub struct MobileContext {
    pub(super) runner: Arc<dyn MobileCommandRunner>,
    pub(super) env: Arc<dyn MobileEnv>,
    pub(super) clock: Arc<dyn MobileClock>,
}

impl MobileContext {
    pub fn system(shell_runner: Option<Arc<dyn MobileShellRunner>>) -> Self {
        Self {
            runner: Arc::new(SystemCommandRunner::new(shell_runner)),
            env: Arc::new(SystemMobileEnv),
            clock: Arc::new(SystemMobileClock),
        }
    }

    pub fn system_tools_only() -> Self {
        Self::system(None)
    }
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

/// Production OS command runner preserving Unix process-group isolation and `SIGKILL` cleanup.
pub struct SystemCommandRunner {
    shell_runner: Option<Arc<dyn MobileShellRunner>>,
}

impl SystemCommandRunner {
    pub fn new(shell_runner: Option<Arc<dyn MobileShellRunner>>) -> Self {
        Self { shell_runner }
    }

    pub fn without_shell() -> Self {
        Self { shell_runner: None }
    }

    async fn run_tool_raw_impl(
        program: &str,
        args: &[String],
        timeout_ms: u64,
        cwd: Option<&Path>,
    ) -> ToolRawOutput {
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
        let mut child = {
            let mut attempt = 0u8;
            loop {
                match cmd.spawn() {
                    Ok(c) => break c,
                    Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 5 => {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(5 * u64::from(attempt))).await;
                    }
                    Err(e) => {
                        return (
                            -1,
                            Vec::new(),
                            format!("spawn {} failed: {}", program, e),
                            false,
                        );
                    }
                }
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
}

impl MobileCommandRunner for SystemCommandRunner {
    fn run_tool_raw<'a>(
        &'a self,
        program: &'a str,
        args: &'a [String],
        timeout_ms: u64,
        cwd: Option<&'a Path>,
    ) -> PortFuture<'a, ToolRawOutput> {
        Box::pin(Self::run_tool_raw_impl(program, args, timeout_ms, cwd))
    }

    fn run_shell_with_policy<'a>(
        &'a self,
        command: &'a str,
        cwd: &'a Path,
        timeout_ms: u64,
        autonomy_profile: &'a str,
    ) -> PortFuture<'a, CommandOutcome> {
        if let Some(sr) = &self.shell_runner {
            sr.run_shell_with_policy(command, cwd, timeout_ms, autonomy_profile)
        } else {
            let cmd = command.to_string();
            Box::pin(async move {
                CommandOutcome {
                    command: cmd,
                    exit_code: -1,
                    timed_out: false,
                    cancelled: false,
                    duration_ms: 0,
                    stdout: String::new(),
                    stderr: "mobile shell runner not configured".into(),
                }
            })
        }
    }

    fn spawn_background(&self, program: &str, args: &[String]) -> Result<i32, String> {
        let mut cmd = Command::new(program);
        cmd.args(args);
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(unix)]
        cmd.process_group(0);
        match cmd.spawn() {
            Ok(mut child) => {
                let pid = child.id().unwrap_or(0) as i32;
                tokio::spawn(async move {
                    let _ = child.wait().await;
                });
                Ok(pid)
            }
            Err(e) => Err(e.to_string()),
        }
    }

    fn kill_process_group(&self, pgid: i32, force: bool) {
        if pgid > 0 {
            #[cfg(unix)]
            unsafe {
                let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
                libc::kill(-pgid, sig);
            }
            #[cfg(not(unix))]
            let _ = force;
        }
    }
}

/// Production OS environment adapter.
pub struct SystemMobileEnv;

impl MobileEnv for SystemMobileEnv {
    fn var(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }
}

/// Production OS clock adapter.
pub struct SystemMobileClock;

fn monotonic_origin() -> Instant {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    *ORIGIN.get_or_init(Instant::now)
}

impl MobileClock for SystemMobileClock {
    fn now_epoch_ms(&self) -> i64 {
        SystemClock.now_ms()
    }

    fn now_monotonic_ms(&self) -> u64 {
        monotonic_origin().elapsed().as_millis() as u64
    }

    fn sleep(&self, duration: Duration) -> PortFuture<'_, ()> {
        Box::pin(tokio::time::sleep(duration))
    }
}
