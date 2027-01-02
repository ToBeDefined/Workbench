mod omp_session;
use omp_session::*;
mod rpc_io;
use rpc_io::*;
mod acp;
mod acp_session;
mod acp_updates;
mod chunk;
mod omp;
#[cfg(test)]
mod tests;
mod workspace_io;

pub(crate) use acp::*;
pub use acp_session::*;
pub(crate) use acp_updates::*;
use chunk::ChunkReassembler;
pub(crate) use omp::*;
pub use workspace_io::{read_workspace_file, resolve_write_path_in_workspace};

// 子模块通过 `use super::*` 复用下列导入；请勿因本文件未直接引用而删除。
use crate::attachments::{ResolvedAttachment, format_context_attachments_for_text};
use crate::tail_buffer::TailBuffer;
use crate::types::{RpcError, RpcResult, new_id, now_ms};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex, mpsc, oneshot};

pub(super) const TOOL_PREVIEW_MAX_CHARS: usize = 4000;

#[derive(Debug, Clone)]
pub enum AgentEvent {
    TextDelta(String),
    ThoughtDelta(String),
    AssistantMessage {
        text: String,
        tokens: i64,
        cost_usd: f64,
    },
    Usage {
        input_tokens: i64,
        output_tokens: i64,
        reasoning_tokens: i64,
        cache_read_tokens: i64,
        cache_write_tokens: i64,
        total_tokens: i64,
        cost_usd: Option<f64>,
        cost_known: bool,
        context_used: Option<i64>,
        context_size: Option<i64>,
    },
    ToolStart {
        id: String,
        name: String,
        args: Value,
    },
    ToolEnd {
        id: String,
        name: String,
        is_error: bool,
        preview: String,
    },
    PlanUpdated {
        items: Value,
    },
    UiRequest {
        id: String,
        method: String,
        params: Value,
    },
    TurnSettled {
        status: String,
        error: Option<String>,
        prompt_id: Option<String>,
    },
    SystemNotice {
        kind: String,
        message: String,
        metadata: Value,
    },
    Exited {
        code: i64,
        stderr_tail: String,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AcpPromptCapabilities {
    pub image: bool,
    pub embedded_context: bool,
}

pub enum DriverCmd {
    Prompt {
        id: String,
        text: String,
        attachments: Vec<ResolvedAttachment>,
        reply: oneshot::Sender<RpcResult<Value>>,
    },
    Steer {
        text: String,
        attachments: Vec<ResolvedAttachment>,
        reply: oneshot::Sender<RpcResult<bool>>,
    },
    Interrupt {
        reply: oneshot::Sender<RpcResult<()>>,
    },
    ReplyUi {
        id: String,
        payload: Value,
    },
    ReplyAcp {
        id: Value,
        result: Value,
    },
    ReplyAcpError {
        id: Value,
        code: i64,
        message: String,
    },
    Close,
}

pub struct DriverHandle {
    pub tx: mpsc::UnboundedSender<DriverCmd>,
    pub events: mpsc::UnboundedReceiver<AgentEvent>,
    pub pgid: i32,
    pub thread_id: String,
    pub driver_kind: String,
    pub closing: Arc<AtomicBool>,
}

impl DriverHandle {
    pub async fn prompt(&self, id: &str, text: &str) -> RpcResult<Value> {
        self.prompt_with_attachments(id, text, Vec::new()).await
    }

    pub async fn prompt_with_attachments(
        &self,
        id: &str,
        text: &str,
        attachments: Vec<ResolvedAttachment>,
    ) -> RpcResult<Value> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(DriverCmd::Prompt {
                id: id.to_string(),
                text: text.to_string(),
                attachments,
                reply: tx,
            })
            .map_err(|_| RpcError::new("DRIVER_EXITED", "agent driver is closed"))?;
        tokio::time::timeout(std::time::Duration::from_secs(60), rx)
            .await
            .map_err(|_| RpcError::new("TIMEOUT", "prompt rpc ack timed out"))?
            .map_err(|_| RpcError::new("DRIVER_EXITED", "prompt reply dropped"))?
    }

    pub fn cmd_sender(&self) -> mpsc::UnboundedSender<DriverCmd> {
        self.tx.clone()
    }

    pub async fn send_steer_via_tx(
        cmd_tx: &mpsc::UnboundedSender<DriverCmd>,
        text: &str,
        attachments: Vec<ResolvedAttachment>,
    ) -> RpcResult<bool> {
        let (tx, rx) = oneshot::channel();
        cmd_tx
            .send(DriverCmd::Steer {
                text: text.to_string(),
                attachments,
                reply: tx,
            })
            .map_err(|_| RpcError::new("DRIVER_EXITED", "agent driver is closed"))?;
        tokio::time::timeout(std::time::Duration::from_secs(10), rx)
            .await
            .map_err(|_| RpcError::new("TIMEOUT", "steer rpc timed out"))?
            .map_err(|_| RpcError::new("DRIVER_EXITED", "steer reply dropped"))?
    }

    pub async fn steer(&self, text: &str) -> RpcResult<bool> {
        self.steer_with_attachments(text, Vec::new()).await
    }

    pub async fn steer_with_attachments(
        &self,
        text: &str,
        attachments: Vec<ResolvedAttachment>,
    ) -> RpcResult<bool> {
        Self::send_steer_via_tx(&self.tx, text, attachments).await
    }

    pub async fn interrupt(&self) -> RpcResult<()> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(DriverCmd::Interrupt { reply: tx })
            .map_err(|_| RpcError::new("DRIVER_EXITED", "agent driver is closed"))?;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(8), rx).await;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn reply_acp(&self, id: Value, result: Value) {
        let _ = self.tx.send(DriverCmd::ReplyAcp { id, result });
    }

    pub(crate) fn ui_responder(&self) -> UiResponder {
        UiResponder {
            tx: self.tx.clone(),
        }
    }

    pub fn close(&self) {
        self.closing.store(true, Ordering::SeqCst);
        let _ = self.tx.send(DriverCmd::Close);
        #[cfg(unix)]
        if self.pgid > 0 {
            kill_process_group(self.pgid, libc::SIGTERM);
        }
    }
}

#[derive(Clone)]
pub struct UiResponder {
    pub tx: mpsc::UnboundedSender<DriverCmd>,
}

impl UiResponder {
    pub(crate) fn reply_ui(&self, id: &str, payload: Value) {
        let _ = self.tx.send(DriverCmd::ReplyUi {
            id: id.to_string(),
            payload,
        });
    }

    pub(crate) fn reply_acp(&self, id: Value, result: Value) {
        let _ = self.tx.send(DriverCmd::ReplyAcp { id, result });
    }

    pub(crate) fn reply_acp_error(&self, id: Value, code: i64, message: &str) {
        let _ = self.tx.send(DriverCmd::ReplyAcpError {
            id,
            code,
            message: message.to_string(),
        });
    }
}

pub use workstation_application::driver_policy::{
    ALLOWED_ACP_BINARIES, has_sensitive_dir_component, is_allowlisted_driver_kind,
};

pub fn validate_driver_binary(
    driver_kind: &str,
    command: Option<&str>,
    server_default_omp: Option<&str>,
    allow_custom_binary: bool,
) -> RpcResult<()> {
    let extra_raw = std::env::var("WORKSTATION_ALLOWED_ACP_BINS").unwrap_or_default();
    let extra_allowed: Vec<&str> = extra_raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    validate_driver_binary_with(
        driver_kind,
        command,
        server_default_omp,
        allow_custom_binary,
        &extra_allowed,
    )
}

pub(crate) fn validate_driver_binary_with(
    driver_kind: &str,
    command: Option<&str>,
    server_default_omp: Option<&str>,
    allow_custom_binary: bool,
    extra_allowed_acp_bins: &[&str],
) -> RpcResult<()> {
    workstation_application::driver_policy::validate_driver_binary_policy(
        driver_kind,
        command,
        server_default_omp,
        allow_custom_binary,
        extra_allowed_acp_bins,
    )
    .map_err(|err| match err {
        workstation_application::DriverPolicyError::Invalid(msg) => RpcError::invalid(msg),
        workstation_application::DriverPolicyError::Forbidden { reason, message } => {
            RpcError::forbidden(message).with_reason(reason)
        }
    })
}

pub struct SpawnDriverSpec {
    pub driver_kind: String,
    pub cwd: String,
    pub session_dir: String,
    pub resume_thread_id: Option<String>,
    pub model: Option<String>,
    pub thinking_level: Option<String>,
    pub autonomy_profile: String,
    pub budget_usd: Option<f64>,
    pub max_time: Option<String>,
    pub driver_command: Option<String>,
    pub env_extra: HashMap<String, String>,
    pub allow_custom_binary: bool,
    pub server_default_omp: Option<String>,
    pub mcp_servers: Vec<Value>,
}

pub(super) fn sanitize_env(extra: &HashMap<String, String>) -> Vec<(String, String)> {
    sanitize_env_from(std::env::vars(), extra)
}

pub(crate) fn sanitize_env_from<I, K, V>(
    base_vars: I,
    extra: &HashMap<String, String>,
) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<String>,
    V: Into<String>,
{
    workstation_application::driver_policy::sanitize_driver_env(base_vars, extra)
}

pub(super) fn make_command(
    program: &str,
    args: &[String],
    cwd: &Path,
    extra_env: &HashMap<String, String>,
) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(sanitize_env(extra_env))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    cmd
}

pub(super) fn extract_assistant_text(msg: &Value) -> (String, i64) {
    workstation_application::driver_policy::extract_assistant_text(msg)
}

/// 测试/集成兼容入口。生产路径经 `AgentDriverRegistry` 解析后直接调用
/// `spawn_omp` / `spawn_acp`（或自定义驱动的 `AgentDriver::spawn`），
/// **不要**在此继续扩张 `match` 臂来接入新驱动。
pub async fn spawn_driver(spec: &SpawnDriverSpec, home: &Path) -> RpcResult<DriverHandle> {
    match spec.driver_kind.as_str() {
        "omp-rpc" => spawn_omp(spec, home).await,
        kind if kind.starts_with("acp") => spawn_acp(spec).await,
        other => Err(RpcError::invalid(format!(
            "unknown driver kind '{other}'; register an AgentDriver instead of extending spawn_driver"
        ))),
    }
}

#[cfg(unix)]
pub(super) fn kill_process_group(pgid: i32, sig: i32) {
    unsafe {
        libc::kill(-pgid, sig);
    }
}
