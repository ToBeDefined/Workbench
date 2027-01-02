use super::{LoadState, Store, pty_spawn};
use crate::pty::{PtyEvent, PtyExitStatus, PtySession, clamp_pty_size};
use crate::types::{Mission, Overview};
use nsh_core::prelude::*;
use std::sync::Arc;

const DEFAULT_PTY_SIZE: (u16, u16) = (100, 30);
const MAX_OUTPUT_BURST_CHUNKS: usize = 400;
const MAX_PENDING_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalCwdState {
    Ready(String),
    Loading,
    Error(String),
}

fn non_empty_trimmed(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn resolve_terminal_cwd_from_parts(
    cwd_override: Option<&str>,
    selected_id: &str,
    ledger: &Mission,
    ledger_state: &LoadState<()>,
    overview: &Overview,
    force_home: bool,
    home_dir: &str,
) -> TerminalCwdState {
    if let Some(o) = cwd_override.and_then(non_empty_trimmed) {
        return TerminalCwdState::Ready(o);
    }

    let sel = selected_id.trim();
    if sel.is_empty() {
        return TerminalCwdState::Ready(home_dir.to_string());
    }

    let ledger_matches = ledger.task.id == sel;
    if ledger_matches {
        if let Some(eff) = non_empty_trimmed(&ledger.task.effective_cwd) {
            return TerminalCwdState::Ready(eff);
        }
        if let Some(cwd) = non_empty_trimmed(&ledger.task.cwd) {
            return TerminalCwdState::Ready(cwd);
        }
    }

    if let Some(summary) = overview
        .missions
        .iter()
        .find(|m| m.id == sel || m.task_id == sel)
    {
        if let Some(eff) = non_empty_trimmed(&summary.effective_cwd) {
            return TerminalCwdState::Ready(eff);
        }
        if let Some(cwd) = non_empty_trimmed(&summary.cwd) {
            return TerminalCwdState::Ready(cwd);
        }
    }

    if force_home || ledger_matches {
        return TerminalCwdState::Ready(home_dir.to_string());
    }

    match ledger_state {
        LoadState::Error(err) => TerminalCwdState::Error(err.clone()),
        LoadState::Loading | LoadState::Idle => TerminalCwdState::Loading,
        LoadState::Ready(_) | LoadState::Empty => TerminalCwdState::Ready(home_dir.to_string()),
    }
}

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
    force_home_task: Signal<String>,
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
            force_home_task: signal(String::new()),
        }
    }

    pub fn status(&self) -> ReadSignal<TerminalStatus> {
        self.status.read_only()
    }

    pub fn local_session(&self) -> ReadSignal<u64> {
        self.local_session.read_only()
    }

    pub fn force_home_for(&self, task_id: &str) {
        self.force_home_task.set(task_id.to_string());
    }

    pub fn resolve_cwd_state(&self, st: &Store, cwd_override: Option<&str>) -> TerminalCwdState {
        let sel = st.selected_id().get();
        let fh = !sel.is_empty() && self.force_home_task.get() == sel;
        st.resolve_terminal_cwd_state(cwd_override, fh)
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

    /// Spawns a PTY session in the given working directory, wires unmount cleanup,
    /// and drives an async output/exit consumer that forwards bytes to `on_output`.
    /// `on_output` returns `true` if bytes were delivered to the mounted terminal widget.
    pub fn attach_session_in_cwd(&self, cwd: &str, on_output: impl Fn(&[u8]) -> bool + 'static) {
        let (init_cols, init_rows) = self.viewport_size.get_untracked();
        let pty_opt = match pty_spawn(cwd, init_cols, init_rows) {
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
    pub fn resolve_terminal_cwd_state(
        &self,
        cwd_override: Option<&str>,
        force_home: bool,
    ) -> TerminalCwdState {
        let selected_id = self.nav.selected_id.get();
        let ledger = self.mission.ledger.get();
        let ledger_state = self.mission.ledger_state.get();
        let overview = self.nav.overview.get();
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_string());
        resolve_terminal_cwd_from_parts(
            cwd_override,
            &selected_id,
            &ledger,
            &ledger_state,
            &overview,
            force_home,
            &home,
        )
    }

    pub fn resolve_terminal_cwd(&self, cwd_override: Option<&str>) -> String {
        match self.resolve_terminal_cwd_state(cwd_override, false) {
            TerminalCwdState::Ready(cwd) => cwd,
            TerminalCwdState::Loading | TerminalCwdState::Error(_) => {
                std::env::var("HOME").unwrap_or_else(|_| "/".to_string())
            }
        }
    }
}
