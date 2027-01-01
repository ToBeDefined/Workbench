use super::{Store, pty_spawn};
use crate::pty::{PtyEvent, PtyExitStatus, PtySession, clamp_pty_size};
use nsh_core::prelude::*;
use std::sync::Arc;

const DEFAULT_PTY_SIZE: (u16, u16) = (100, 30);
const MAX_OUTPUT_BURST_CHUNKS: usize = 400;
const MAX_PENDING_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalStatus {
    Running,
    Exited(Option<PtyExitStatus>),
    SpawnFailed(String),
}

impl TerminalStatus {
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running)
    }

    pub fn tone(&self) -> &'static str {
        match self {
            Self::Running => "ok",
            Self::Exited(Some(status)) if status.is_clean_exit() => "warn",
            Self::Exited(_) | Self::SpawnFailed(_) => "bad",
        }
    }

    pub fn badge_label(&self) -> String {
        match self {
            Self::Running => "运行中".to_string(),
            Self::Exited(Some(PtyExitStatus::Exited(code))) => format!("已退出 ({code})"),
            Self::Exited(Some(PtyExitStatus::Signaled(sig))) => format!("已终止 (sig {sig})"),
            Self::Exited(_) => "已退出".to_string(),
            Self::SpawnFailed(_) => "启动失败".to_string(),
        }
    }

    pub fn banner_message(&self) -> String {
        match self {
            Self::Running => String::new(),
            Self::Exited(Some(status)) => status.summary(),
            Self::Exited(None) => "Shell 会话已退出".to_string(),
            Self::SpawnFailed(err) => format!("启动 Shell 失败：{err}"),
        }
    }
}

/// State-layer PTY lifecycle manager for a single terminal panel instance.
/// Owns OS process spawning, cleanup on unmount, resize/input routing,
/// and async output/exit stream consumption so view code stays pure UI.
#[derive(Clone, Copy)]
pub struct TerminalService {
    session: Stored<Option<Arc<PtySession>>>,
    local_session: Signal<u64>,
    viewport_size: Signal<(u16, u16)>,
    status: Signal<TerminalStatus>,
}

impl Default for TerminalService {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalService {
    pub fn new() -> Self {
        Self {
            session: stored(None::<Arc<PtySession>>),
            local_session: signal(0_u64),
            viewport_size: signal(DEFAULT_PTY_SIZE),
            status: signal(TerminalStatus::Running),
        }
    }

    pub fn status(&self) -> ReadSignal<TerminalStatus> {
        self.status.read_only()
    }

    pub fn local_session(&self) -> ReadSignal<u64> {
        self.local_session.read_only()
    }

    pub fn send_interrupt(&self) {
        self.send_input(b"\x03");
    }

    pub fn send_clear(&self) {
        self.send_input(b"clear\r");
    }

    pub fn send_input(&self, bytes: &[u8]) {
        if let Some(p) = self.session.get() {
            p.write(bytes);
        }
    }

    pub fn restart(&self) {
        self.session.with(|s| {
            if let Some(p) = s.take() {
                p.stop();
            }
        });
        self.status.set(TerminalStatus::Running);
        self.local_session.update(|n| *n += 1);
    }

    pub fn resize(&self, cols: u32, rows: u32) {
        let c = cols.min(u16::MAX as u32) as u16;
        let r = rows.min(u16::MAX as u32) as u16;
        let clamped = clamp_pty_size(c, r);
        if self.viewport_size.get_untracked() != clamped {
            self.viewport_size.set(clamped);
        }
        if let Some(p) = self.session.get() {
            p.resize(clamped.0, clamped.1);
        }
    }

    /// Spawns a PTY session in the resolved working directory, wires unmount cleanup,
    /// and drives an async output/exit consumer that forwards bytes to `on_output`.
    /// `on_output` returns `true` if bytes were delivered to the mounted terminal widget.
    pub fn attach_session(
        &self,
        st: &Store,
        cwd_override: Option<&str>,
        on_output: impl Fn(&[u8]) -> bool + 'static,
    ) {
        let cwd = st.resolve_terminal_cwd(cwd_override);
        let (init_cols, init_rows) = self.viewport_size.get_untracked();
        let pty_opt = match pty_spawn(&cwd, init_cols, init_rows) {
            Ok(p) => {
                self.session.with(|s| *s = Some(p.clone()));
                self.status.set(TerminalStatus::Running);
                Some(p)
            }
            Err(err) => {
                self.session.with(|s| *s = None);
                self.status
                    .set(TerminalStatus::SpawnFailed(err.to_string()));
                None
            }
        };
        let event_rx = pty_opt.as_ref().and_then(|p| p.take_event_rx());
        let pty_owned = stored(pty_opt);
        let pty_tick = pty_owned;
        cleanup(move || {
            pty_owned.with(|o| {
                if let Some(p) = o.take() {
                    p.stop();
                }
            });
        });

        let status_sig = self.status;
        if let Some(mut rx) = event_rx {
            spawn(async move {
                let mut pending = Vec::new();
                while let Some(event) = rx.recv().await {
                    let mut exited: Option<PtyExitStatus> = None;
                    let mut chunks = 0usize;
                    match event {
                        PtyEvent::Output(chunk) => {
                            pending.extend_from_slice(&chunk);
                            chunks = 1;
                        }
                        PtyEvent::Exited(status) => exited = Some(status),
                    }
                    if exited.is_none() {
                        while chunks < MAX_OUTPUT_BURST_CHUNKS {
                            match rx.try_recv() {
                                Ok(PtyEvent::Output(chunk)) => {
                                    pending.extend_from_slice(&chunk);
                                    chunks += 1;
                                }
                                Ok(PtyEvent::Exited(status)) => {
                                    exited = Some(status);
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                    }
                    if !pending.is_empty() {
                        if on_output(&pending) {
                            pending.clear();
                        } else if pending.len() > MAX_PENDING_BYTES {
                            let excess = pending.len() - MAX_PENDING_BYTES;
                            pending.drain(..excess);
                        }
                    }
                    if let Some(status) = exited {
                        if status_sig.get_untracked().is_running() {
                            status_sig.set(TerminalStatus::Exited(Some(status)));
                        }
                        break;
                    }
                }
                if let Some(p) = pty_tick.get()
                    && !p.is_running()
                    && status_sig.get_untracked().is_running()
                {
                    status_sig.set(TerminalStatus::Exited(p.exit_status()));
                }
            });
        }
    }
}

impl Store {
    pub fn resolve_terminal_cwd(&self, cwd_override: Option<&str>) -> String {
        if let Some(o) = cwd_override
            && !o.trim().is_empty()
        {
            return o.trim().to_string();
        }
        let eff = self.ledger.get().task.effective_cwd.clone();
        if !eff.trim().is_empty() {
            return eff;
        }
        std::env::var("HOME").unwrap_or_else(|_| "/".to_string())
    }
}
