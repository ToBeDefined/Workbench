use crate::attachments::{ResolvedAttachment, format_context_attachments_for_text};
use crate::tail_buffer::TailBuffer;
use crate::types::{RpcError, RpcResult, new_id, now_ms};
use base64::Engine;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex, mpsc, oneshot};

const TOOL_PREVIEW_MAX_CHARS: usize = 4000;

fn extract_acp_content_block(block: &Value) -> Option<String> {
    if let Some(s) = block.as_str() {
        let t = s.trim();
        return (!t.is_empty()).then(|| t.to_string());
    }
    let obj = block.as_object()?;
    let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "content" => {
            if let Some(inner) = obj.get("content") {
                return extract_acp_content_block(inner);
            }
        }
        "text" => {
            if let Some(t) = obj.get("text").and_then(Value::as_str) {
                let t = t.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
        "diff" => {
            let path = obj.get("path").and_then(Value::as_str).unwrap_or("");
            let old_text = obj.get("oldText").and_then(Value::as_str).unwrap_or("");
            let new_text = obj.get("newText").and_then(Value::as_str).unwrap_or("");
            let mut parts = Vec::new();
            if !path.is_empty() {
                parts.push(format!("diff: {path}"));
            }
            if !old_text.is_empty() && new_text.is_empty() {
                parts.push(format!("- {old_text}"));
            } else if !new_text.is_empty() {
                parts.push(new_text.to_string());
            }
            if !parts.is_empty() {
                return Some(parts.join("\n"));
            }
        }
        "terminal" => {
            if let Some(tid) = obj.get("terminalId").and_then(Value::as_str)
                && !tid.trim().is_empty()
            {
                return Some(format!("terminal: {}", tid.trim()));
            }
        }
        _ => {}
    }
    if let Some(t) = obj.get("text").and_then(Value::as_str)
        && !t.trim().is_empty()
    {
        return Some(t.trim().to_string());
    }
    if let Some(c) = obj.get("content").and_then(Value::as_str)
        && !c.trim().is_empty()
    {
        return Some(c.trim().to_string());
    }
    let raw = serde_json::to_string(block).unwrap_or_default();
    (!raw.is_empty() && raw != "{}" && raw != "null").then_some(raw)
}

fn summarize_acp_raw_output(raw: &Value) -> String {
    if let Some(s) = raw.as_str() {
        return s.trim().to_string();
    }
    if let Some(obj) = raw.as_object() {
        for key in [
            "formatted_output",
            "formattedOutput",
            "output",
            "text",
            "summary",
            "message",
        ] {
            if let Some(s) = obj.get(key).and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                return s.trim().to_string();
            }
        }
        let stdout = obj
            .get("stdout")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let stderr = obj
            .get("stderr")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !stdout.is_empty() || !stderr.is_empty() {
            return match (stdout.is_empty(), stderr.is_empty()) {
                (false, true) => stdout.to_string(),
                (true, false) => stderr.to_string(),
                (false, false) => format!("{stdout}\n{stderr}"),
                (true, true) => String::new(),
            };
        }
        if let Some(err) = obj.get("error").and_then(Value::as_str)
            && !err.trim().is_empty()
        {
            return err.trim().to_string();
        }
    }
    if raw.is_null() {
        return String::new();
    }
    let serialized = serde_json::to_string(raw).unwrap_or_default();
    if serialized == "{}" || serialized == "[]" {
        String::new()
    } else {
        serialized
    }
}

pub(crate) fn extract_acp_tool_preview(upd: &Value) -> String {
    let from_content = match upd.get("content") {
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(extract_acp_content_block)
            .collect::<Vec<_>>()
            .join("\n"),
        Some(v) if !v.is_null() => extract_acp_content_block(v).unwrap_or_default(),
        _ => String::new(),
    };
    let chosen = if !from_content.trim().is_empty() {
        from_content
    } else if let Some(raw) = upd.get("rawOutput") {
        summarize_acp_raw_output(raw)
    } else {
        String::new()
    };
    crate::types::truncate_chars(&chosen, TOOL_PREVIEW_MAX_CHARS)
}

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
        unsafe {
            if self.pgid > 0 {
                libc::kill(-self.pgid, libc::SIGTERM);
            }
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

fn sanitize_env(extra: &HashMap<String, String>) -> Vec<(String, String)> {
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

fn make_command(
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

pub(crate) fn resolve_omp_bin(explicit: Option<&str>) -> RpcResult<String> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let path_env = std::env::var("PATH").ok();
    resolve_omp_bin_with(explicit, home.as_deref(), path_env.as_deref())
}

pub(crate) fn resolve_omp_bin_with(
    explicit: Option<&str>,
    home: Option<&Path>,
    path_env: Option<&str>,
) -> RpcResult<String> {
    if let Some(p) = explicit.filter(|s| !s.is_empty()) {
        if Path::new(p).is_file() {
            return Ok(p.to_string());
        }
        if !p.contains('/')
            && let Some(path_env) = path_env
        {
            for d in path_env.split(':') {
                let cand = Path::new(d).join(p);
                if cand.is_file() {
                    return Ok(cand.to_string_lossy().into_owned());
                }
            }
        }
        return Err(
            RpcError::new("INFRA_ERROR", format!("omp binary not executable: {}", p))
                .with_reason("omp_binary_not_found"),
        );
    }
    if let Some(home) = home {
        let tern = home.join("Library/Application Support/Tern/omp/bin/omp");
        if tern.is_file() {
            return Ok(tern.to_string_lossy().into_owned());
        }
    }
    if let Some(path_env) = path_env {
        for d in path_env.split(':') {
            let cand = Path::new(d).join("omp");
            if cand.is_file() {
                return Ok(cand.to_string_lossy().into_owned());
            }
        }
    }
    Err(RpcError::new(
        "INFRA_ERROR",
        "omp binary not found on PATH or Tern managed path",
    )
    .with_reason("omp_binary_not_found"))
}

pub(crate) fn write_overlay_yaml(home: &Path, tag: &str, _autonomy: &str) -> RpcResult<PathBuf> {
    let dir = home.join("overlays");
    std::fs::create_dir_all(&dir).map_err(internal_err)?;
    let safe_tag: String = tag
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let p = dir.join(format!("overlay-{}-{}.yml", safe_tag, now_ms()));
    let content = "task:\n  maxConcurrency: 4\n  maxRuntimeMs: 1800000\n  softRequestBudget: 200\ntools:\n  approvalMode: always-ask\ngoal:\n  continuationModes:\n    - rpc\n";
    std::fs::write(&p, content).map_err(internal_err)?;
    Ok(p)
}

fn internal_err<E: std::fmt::Display>(e: E) -> RpcError {
    RpcError::internal(e)
}

const STDERR_TAIL_MAX_BYTES: usize = 16 * 1024;

fn spawn_stderr_tail_reader<R>(stderr: R) -> Arc<Mutex<TailBuffer>>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    let stderr_tail = Arc::new(Mutex::new(TailBuffer::new(STDERR_TAIL_MAX_BYTES)));
    let st = stderr_tail.clone();
    tokio::spawn(async move {
        let mut reader = BufReader::new(stderr);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let mut s = st.lock().await;
                    s.push_str(&line);
                }
            }
        }
    });
    stderr_tail
}

type PendingMap = Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>;
type StdinShared<W> = Arc<tokio::sync::Mutex<W>>;

async fn write_line_stdin<W>(stdin: &StdinShared<W>, v: &Value) -> RpcResult<()>
where
    W: AsyncWrite + Unpin,
{
    let mut guard = stdin.lock().await;
    crate::ndjson::write_json_line(&mut *guard, v)
        .await
        .map_err(|e| {
            if e.is::<serde_json::Error>() {
                internal_err(e)
            } else {
                RpcError::new("DRIVER_EXITED", format!("stdin write failed: {}", e))
            }
        })
}

async fn call_rpc<W>(
    stdin: &StdinShared<W>,
    pending: &PendingMap,
    mut frame: Value,
    timeout_ms: u64,
) -> RpcResult<Value>
where
    W: AsyncWrite + Unpin,
{
    let key = frame
        .get("id")
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .unwrap_or_else(new_id_fallback);
    fn new_id_fallback() -> String {
        new_id("rpc")
    }
    if frame.get("id").and_then(Value::as_str).is_none()
        && let Some(obj) = frame.as_object_mut()
    {
        obj.insert("id".into(), Value::String(key.clone()));
    }
    let (tx, rx) = oneshot::channel();
    pending.lock().await.insert(key.clone(), tx);
    if let Err(e) = write_line_stdin(stdin, &frame).await {
        pending.lock().await.remove(&key);
        return Err(e);
    }
    match tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), rx).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(_)) => Err(RpcError::new("DRIVER_EXITED", "rpc reply channel closed")),
        Err(_) => {
            pending.lock().await.remove(&key);
            Err(RpcError::new("TIMEOUT", "agent rpc request timed out"))
        }
    }
}

struct ChunkReassembler {
    chunk_id: String,
    count: usize,
    next: usize,
    bytes: Vec<u8>,
    byte_length: usize,
}

impl ChunkReassembler {
    fn new() -> Self {
        Self {
            chunk_id: String::new(),
            count: 0,
            next: 0,
            bytes: Vec::new(),
            byte_length: 0,
        }
    }
    fn push(&mut self, f: &Value) -> Option<Value> {
        if f.get("type").and_then(Value::as_str) != Some("rpc_chunk") {
            self.reset();
            return Some(f.clone());
        }
        let cid = f.get("chunkId")?.as_str()?.to_string();
        let idx = f.get("index")?.as_u64()? as usize;
        let cnt = f.get("count")?.as_u64()? as usize;
        let bl = f.get("byteLength")?.as_u64()? as usize;
        let data = f.get("data")?.as_str()?;
        if !(2..=512).contains(&cnt) || bl > 64 * 1024 * 1024 {
            self.reset();
            return None;
        }
        if self.count == 0 {
            if idx != 0 {
                self.reset();
                return None;
            }
            self.chunk_id = cid.clone();
            self.count = cnt;
            self.byte_length = bl;
            self.bytes = Vec::with_capacity(bl.min(4 * 1024 * 1024));
            self.next = 0;
        }
        if self.chunk_id != cid || cnt != self.count || idx != self.next {
            self.reset();
            return None;
        }
        if let Ok(dec) = base64::engine::general_purpose::STANDARD.decode(data) {
            self.bytes.extend_from_slice(&dec);
        }
        self.next += 1;
        if self.next == self.count {
            let assembled = std::mem::take(&mut self.bytes);
            self.reset();
            if assembled.len() == bl
                && let Ok(v) = serde_json::from_slice::<Value>(&assembled)
            {
                return Some(v);
            }
        }
        None
    }
    fn reset(&mut self) {
        self.chunk_id.clear();
        self.count = 0;
        self.next = 0;
        self.bytes.clear();
        self.byte_length = 0;
    }
}

const OMP_SESSION_STATS_TIMEOUT_MS: u64 = 400;

#[derive(Debug, Default)]
struct OmpStatsBaseline {
    input_tokens: i64,
    output_tokens: i64,
    reasoning_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    total_tokens: i64,
    cost_usd: f64,
}

#[derive(Debug, Default)]
struct AcpUsageBaseline {
    cost_usd: f64,
    context_used: i64,
}

fn json_i64_field(obj: &Value, keys: &[&str]) -> i64 {
    for k in keys {
        if let Some(v) = obj.get(*k).and_then(Value::as_i64) {
            return v.max(0);
        }
    }
    0
}

fn parse_omp_session_stats(resp: &Value, baseline: &mut OmpStatsBaseline) -> Option<AgentEvent> {
    if resp.get("success").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let d = resp.get("data").unwrap_or(resp);
    if !d.is_object() {
        return None;
    }

    let tok_obj = d.get("tokens");
    let cum_in = tok_obj
        .map(|t| json_i64_field(t, &["input", "inputTokens"]))
        .unwrap_or(0);
    let cum_out = tok_obj
        .map(|t| json_i64_field(t, &["output", "outputTokens"]))
        .unwrap_or(0);
    let cum_reason = tok_obj
        .map(|t| json_i64_field(t, &["reasoning", "reasoningTokens"]))
        .unwrap_or(0);
    let cum_cache_r = tok_obj
        .map(|t| json_i64_field(t, &["cacheRead", "cacheReadTokens"]))
        .unwrap_or(0);
    let cum_cache_w = tok_obj
        .map(|t| json_i64_field(t, &["cacheWrite", "cacheWriteTokens"]))
        .unwrap_or(0);
    let raw_total = tok_obj
        .map(|t| json_i64_field(t, &["total", "totalTokens"]))
        .unwrap_or(0);
    let sum_parts = cum_in
        .saturating_add(cum_out)
        .saturating_add(cum_reason)
        .saturating_add(cum_cache_r)
        .saturating_add(cum_cache_w);
    let cum_total = raw_total.max(sum_parts);

    let input_tokens = (cum_in - baseline.input_tokens).max(0);
    let output_tokens = (cum_out - baseline.output_tokens).max(0);
    let reasoning_tokens = (cum_reason - baseline.reasoning_tokens).max(0);
    let cache_read_tokens = (cum_cache_r - baseline.cache_read_tokens).max(0);
    let cache_write_tokens = (cum_cache_w - baseline.cache_write_tokens).max(0);
    let total_tokens = (cum_total - baseline.total_tokens).max(0);

    baseline.input_tokens = baseline.input_tokens.max(cum_in);
    baseline.output_tokens = baseline.output_tokens.max(cum_out);
    baseline.reasoning_tokens = baseline.reasoning_tokens.max(cum_reason);
    baseline.cache_read_tokens = baseline.cache_read_tokens.max(cum_cache_r);
    baseline.cache_write_tokens = baseline.cache_write_tokens.max(cum_cache_w);
    baseline.total_tokens = baseline.total_tokens.max(cum_total);

    let explicit_unknown = d.get("costKnown").and_then(Value::as_bool) == Some(false);
    let raw_cost = if explicit_unknown {
        None
    } else {
        d.get("cost")
            .and_then(|c| {
                c.as_f64().or_else(|| {
                    c.get("total")
                        .or_else(|| c.get("amount"))
                        .and_then(Value::as_f64)
                })
            })
            .filter(|v| v.is_finite() && *v >= 0.0)
    };
    let (cost_usd, cost_known) = match raw_cost {
        Some(cum_cost) => {
            let delta = (cum_cost - baseline.cost_usd).max(0.0);
            baseline.cost_usd = baseline.cost_usd.max(cum_cost);
            (Some(delta), true)
        }
        None => (None, false),
    };

    let cu = d.get("contextUsage");
    let context_used = cu
        .and_then(|c| c.get("tokens").or_else(|| c.get("used")))
        .and_then(Value::as_i64)
        .filter(|v| *v >= 0);
    let context_size = cu
        .and_then(|c| {
            c.get("contextWindow")
                .or_else(|| c.get("size"))
                .or_else(|| c.get("contextSize"))
                .or_else(|| c.get("limit"))
        })
        .and_then(Value::as_i64)
        .filter(|v| *v > 0);

    if total_tokens == 0 && !cost_known && context_used.is_none() && context_size.is_none() {
        return None;
    }

    Some(AgentEvent::Usage {
        input_tokens,
        output_tokens,
        reasoning_tokens,
        cache_read_tokens,
        cache_write_tokens,
        total_tokens,
        cost_usd,
        cost_known,
        context_used,
        context_size,
    })
}

async fn query_omp_session_stats<W: AsyncWrite + Unpin + Send + 'static>(
    stdin: &StdinShared<W>,
    pending: &PendingMap,
    baseline: &Arc<Mutex<OmpStatsBaseline>>,
) -> Option<AgentEvent> {
    let resp = call_rpc(
        stdin,
        pending,
        json!({ "type": "get_session_stats" }),
        OMP_SESSION_STATS_TIMEOUT_MS,
    )
    .await
    .ok()?;
    let mut guard = baseline.lock().await;
    parse_omp_session_stats(&resp, &mut guard)
}

fn parse_acp_usage_update(upd: &Value, baseline: &mut AcpUsageBaseline) -> Option<AgentEvent> {
    let context_used = upd.get("used").and_then(Value::as_i64).filter(|v| *v >= 0);
    let context_size = upd.get("size").and_then(Value::as_i64).filter(|v| *v > 0);

    let raw_cost = upd
        .get("cost")
        .and_then(|c| {
            if let Some(n) = c.as_f64() {
                return Some(n);
            }
            let currency_ok = c
                .get("currency")
                .and_then(Value::as_str)
                .map(|cur| cur.eq_ignore_ascii_case("USD"))
                .unwrap_or(true);
            if !currency_ok {
                return None;
            }
            c.get("amount").and_then(Value::as_f64)
        })
        .filter(|v| v.is_finite() && *v >= 0.0);

    let (cost_usd, cost_known) = match raw_cost {
        Some(cum_cost) => {
            let delta = (cum_cost - baseline.cost_usd).max(0.0);
            baseline.cost_usd = baseline.cost_usd.max(cum_cost);
            (Some(delta), true)
        }
        None => (None, false),
    };

    let tok_obj = upd.get("usage").or_else(|| upd.get("tokens"));
    let input_tokens = tok_obj
        .map(|t| json_i64_field(t, &["inputTokens", "input"]))
        .unwrap_or(0);
    let output_tokens = tok_obj
        .map(|t| json_i64_field(t, &["outputTokens", "output"]))
        .unwrap_or(0);
    let reasoning_tokens = tok_obj
        .map(|t| json_i64_field(t, &["reasoningTokens", "reasoning"]))
        .unwrap_or(0);
    let cache_read_tokens = tok_obj
        .map(|t| json_i64_field(t, &["cacheReadTokens", "cacheRead"]))
        .unwrap_or(0);
    let cache_write_tokens = tok_obj
        .map(|t| json_i64_field(t, &["cacheWriteTokens", "cacheWrite"]))
        .unwrap_or(0);
    let explicit_total = tok_obj
        .map(|t| json_i64_field(t, &["totalTokens", "total"]))
        .unwrap_or(0);
    let parts_sum = input_tokens
        .saturating_add(output_tokens)
        .saturating_add(reasoning_tokens)
        .saturating_add(cache_read_tokens)
        .saturating_add(cache_write_tokens);
    let mut total_tokens = explicit_total.max(parts_sum);
    if let Some(used) = context_used {
        let delta_used = (used - baseline.context_used).max(0);
        baseline.context_used = used;
        if total_tokens == 0 {
            total_tokens = delta_used;
        }
    }

    if total_tokens == 0 && !cost_known && context_used.is_none() && context_size.is_none() {
        return None;
    }

    Some(AgentEvent::Usage {
        input_tokens,
        output_tokens,
        reasoning_tokens,
        cache_read_tokens,
        cache_write_tokens,
        total_tokens,
        cost_usd,
        cost_known,
        context_used,
        context_size,
    })
}

fn extract_assistant_text(msg: &Value) -> (String, i64) {
    workstation_application::driver_policy::extract_assistant_text(msg)
}

pub async fn spawn_driver(spec: &SpawnDriverSpec, home: &Path) -> RpcResult<DriverHandle> {
    if spec.driver_kind == "omp-rpc" {
        spawn_omp(spec, home).await
    } else {
        spawn_acp(spec).await
    }
}

pub(crate) fn build_omp_args(
    spec: &SpawnDriverSpec,
    overlay_path: &Path,
    session_id: &str,
    is_resume: bool,
    session_dir: &Path,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "--mode".into(),
        "rpc".into(),
        "--cwd".into(),
        spec.cwd.clone(),
        "--config".into(),
        overlay_path.to_string_lossy().into_owned(),
    ];
    if is_resume {
        let looks_uuid = session_id.len() == 36 && session_id.matches('-').count() == 4;
        if looks_uuid {
            args.push("--session-id".into());
            args.push(session_id.to_lowercase());
        } else {
            args.push("--resume".into());
            args.push(session_id.to_string());
        }
    } else {
        args.push("--session-id".into());
        args.push(session_id.to_string());
    }
    if !session_dir.as_os_str().is_empty() {
        args.push("--session-dir".into());
        args.push(session_dir.to_string_lossy().into_owned());
    }
    if let Some(m) = spec
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
    {
        args.push("--model".into());
        args.push(m.to_string());
    }
    if let Some(level) = spec
        .thinking_level
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
    {
        args.push("--thinking".into());
        args.push(level.to_string());
    }
    if let Some(b) = spec.budget_usd.filter(|v| *v > 0.0) {
        args.push("--max-cost".into());
        args.push(b.to_string());
    }
    if let Some(mt) = &spec.max_time {
        args.push("--max-time".into());
        args.push(mt.clone());
    }
    args
}

async fn spawn_omp(spec: &SpawnDriverSpec, home: &Path) -> RpcResult<DriverHandle> {
    validate_driver_binary(
        "omp-rpc",
        spec.driver_command.as_deref(),
        spec.server_default_omp.as_deref(),
        spec.allow_custom_binary,
    )?;
    let omp_bin = resolve_omp_bin(spec.driver_command.as_deref())?;
    let cwd = PathBuf::from(&spec.cwd);
    let overlay_path = write_overlay_yaml(home, &new_id("sess"), &spec.autonomy_profile)?;
    let session_dir = PathBuf::from(&spec.session_dir);
    std::fs::create_dir_all(&session_dir).ok();

    let is_resume = spec
        .resume_thread_id
        .as_ref()
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    let session_id = if is_resume {
        spec.resume_thread_id.clone().unwrap()
    } else {
        uuid::Uuid::new_v4().to_string()
    };

    let args = build_omp_args(spec, &overlay_path, &session_id, is_resume, &session_dir);

    let mut child = make_command(&omp_bin, &args, &cwd, &spec.env_extra)
        .spawn()
        .map_err(|e| {
            RpcError::new("INFRA_ERROR", format!("failed to spawn omp: {}", e))
                .with_reason("omp_spawn_failed")
        })?;
    let pgid = child.id().unwrap_or(0) as i32;
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let stdin_shared = Arc::new(tokio::sync::Mutex::new(stdin));
    let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));

    // stderr tail ring for crash diagnostics
    let stderr_tail = spawn_stderr_tail_reader(stderr);

    let mut reader = BufReader::new(stdout);
    let early = match omp_handshake(&mut reader, &stdin_shared).await {
        Ok(early) => early,
        Err(e) => {
            let _ = child.kill().await;
            return Err(e);
        }
    };

    let wait_exit = async move {
        match tokio::time::timeout(std::time::Duration::from_secs(3), child.wait()).await {
            Ok(Ok(st)) => st.code().unwrap_or(-1) as i64,
            _ => {
                let _ = child.kill().await;
                -1
            }
        }
    };

    start_omp_tasks(
        reader,
        wait_exit,
        stdin_shared,
        pending,
        stderr_tail,
        early,
        session_id,
        pgid,
    )
    .await
}

async fn omp_handshake<R, W>(reader: &mut R, stdin_shared: &StdinShared<W>) -> RpcResult<Vec<Value>>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    // Await ready frame with timeout before negotiate
    let mut ready_line = String::new();
    let ready_res = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            ready_line.clear();
            let n = reader.read_line(&mut ready_line).await?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "omp exited before ready",
                ));
            }
            if let Ok(v) = serde_json::from_str::<Value>(&ready_line)
                && v.get("type").and_then(Value::as_str) == Some("ready")
            {
                return Ok(v);
            }
        }
    })
    .await;
    match ready_res {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => {
            return Err(
                RpcError::new("INFRA_ERROR", format!("omp exited before ready: {}", e))
                    .with_reason("omp_handshake_eof"),
            );
        }
        Err(_) => {
            return Err(
                RpcError::new("TIMEOUT", "omp ready handshake timed out after 30s")
                    .with_reason("omp_ready_timeout"),
            );
        }
    }

    // negotiate_protocol(2)
    let id = new_id("neg");
    let frame = json!({ "type": "negotiate_protocol", "protocolVersion": 2, "id": id });
    write_line_stdin(stdin_shared, &frame).await?;
    // Read negotiation response inline from buffered reader (other frames buffered into early list)
    let mut early: Vec<Value> = Vec::new();
    let neg_fut = async {
        loop {
            let mut l = String::new();
            let n = reader.read_line(&mut l).await?;
            if n == 0 {
                return Ok::<bool, std::io::Error>(false);
            }
            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                if v.get("type").and_then(Value::as_str) == Some("response")
                    && v.get("id").and_then(Value::as_str) == Some(id.as_str())
                {
                    let success = v.get("success").and_then(Value::as_bool).unwrap_or(false);
                    let pv = v
                        .get("data")
                        .and_then(|d| d.get("protocolVersion"))
                        .and_then(Value::as_i64);
                    return Ok::<bool, std::io::Error>(success && pv == Some(2));
                }
                early.push(v);
            }
        }
    };
    let neg_ok = tokio::time::timeout(std::time::Duration::from_secs(20), neg_fut).await;
    match neg_ok {
        Ok(Ok(true)) => Ok(early),
        Ok(Ok(false)) => Err(RpcError::new(
            "UNSUPPORTED_CAPABILITY",
            "omp rejected protocolVersion 2",
        )
        .with_reason("protocol_v2_rejected")),
        Ok(Err(e)) => Err(RpcError::new(
            "INFRA_ERROR",
            format!("omp negotiate read error: {}", e),
        )),
        Err(_) => Err(RpcError::new("TIMEOUT", "omp negotiate_protocol timed out")),
    }
}

#[cfg(test)]
async fn start_omp_on_streams<R, W, F>(
    mut reader: R,
    stdin: W,
    stderr_tail: Arc<Mutex<TailBuffer>>,
    thread_id: String,
    pgid: i32,
    wait_exit: F,
) -> RpcResult<DriverHandle>
where
    R: AsyncBufRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
    F: std::future::Future<Output = i64> + Send + 'static,
{
    let stdin_shared = Arc::new(tokio::sync::Mutex::new(stdin));
    let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
    let early = omp_handshake(&mut reader, &stdin_shared).await?;
    start_omp_tasks(
        reader,
        wait_exit,
        stdin_shared,
        pending,
        stderr_tail,
        early,
        thread_id,
        pgid,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn start_omp_tasks<R, W, F>(
    mut reader: R,
    wait_exit: F,
    stdin_shared: StdinShared<W>,
    pending: PendingMap,
    stderr_tail: Arc<Mutex<TailBuffer>>,
    early: Vec<Value>,
    thread_id: String,
    pgid: i32,
) -> RpcResult<DriverHandle>
where
    R: AsyncBufRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
    F: std::future::Future<Output = i64> + Send + 'static,
{
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<DriverCmd>();
    let (ev_tx, ev_rx) = mpsc::unbounded_channel::<AgentEvent>();

    let pending_w = pending.clone();
    let stdin_w = stdin_shared.clone();
    let turn_epoch = Arc::new(AtomicU64::new(0));
    let turn_epoch_w = turn_epoch.clone();
    let closing = Arc::new(AtomicBool::new(false));
    let closing_w = closing.clone();
    let closing_h = closing.clone();
    let last_settled_epoch = Arc::new(AtomicU64::new(0));
    let stats_baseline = Arc::new(Mutex::new(OmpStatsBaseline::default()));

    // Writer loop
    let ev_tx_w = ev_tx.clone();
    tokio::spawn(async move {
        while let Some(cmd) = cmd_rx.recv().await {
            match cmd {
                DriverCmd::Prompt {
                    id,
                    text,
                    attachments,
                    reply,
                } => {
                    turn_epoch_w.fetch_add(1, Ordering::SeqCst);
                    let message = format_context_attachments_for_text(&text, &attachments);
                    let images = build_omp_images_array(&attachments);
                    let mut f = json!({ "type": "prompt", "id": id, "message": message });
                    if !images.is_empty() {
                        f["images"] = Value::Array(images);
                    }
                    let r = call_rpc(&stdin_w, &pending_w, f, 30_000).await;
                    match r {
                        Ok(v) if v.get("success").and_then(Value::as_bool) == Some(false) => {
                            let msg = v
                                .get("error")
                                .and_then(Value::as_str)
                                .unwrap_or("prompt rejected by agent")
                                .to_string();
                            let _ = reply.send(Err(RpcError::new("PROMPT_REJECTED", msg)
                                .with_reason("prompt_rejected")));
                        }
                        Ok(v)
                            if v.get("data")
                                .and_then(|d| d.get("agentInvoked"))
                                .and_then(Value::as_bool)
                                == Some(false) =>
                        {
                            // omp PromptAck contract: agentInvoked=false means prompt completed locally and NO prompt_result follows.
                            // Enqueue TurnSettled BEFORE releasing prompt() so pump_turn never waits 30min for a frame that never comes.
                            let _ = ev_tx_w.send(AgentEvent::TurnSettled {
                                status: "completed".into(),
                                error: None,
                                prompt_id: Some(id.clone()),
                            });
                            let _ = reply.send(Ok(v));
                        }
                        other => {
                            let _ = reply.send(other);
                        }
                    }
                }
                DriverCmd::Steer {
                    text,
                    attachments,
                    reply,
                } => {
                    let message = format_context_attachments_for_text(&text, &attachments);
                    let images = build_omp_images_array(&attachments);
                    let mut f = json!({ "type": "steer", "message": message });
                    if !images.is_empty() {
                        f["images"] = Value::Array(images);
                    }
                    let r = call_rpc(&stdin_w, &pending_w, f, 10_000).await;
                    let injected = r
                        .as_ref()
                        .ok()
                        .and_then(|v| v.get("success"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let out = r.map(|_| injected);
                    let _ = reply.send(out);
                }
                DriverCmd::Interrupt { reply } => {
                    let f = json!({ "type": "abort" });
                    let _ = call_rpc(&stdin_w, &pending_w, f, 8_000).await;
                    let _ = reply.send(Ok(()));
                }
                DriverCmd::ReplyUi { id, payload } => {
                    let mut f = payload;
                    if let Some(obj) = f.as_object_mut() {
                        obj.insert("type".into(), Value::String("extension_ui_response".into()));
                        obj.insert("id".into(), Value::String(id));
                    }
                    let _ = write_line_stdin(&stdin_w, &f).await;
                }
                DriverCmd::ReplyAcp { .. } | DriverCmd::ReplyAcpError { .. } => {}
                DriverCmd::Close => {
                    closing_w.store(true, Ordering::SeqCst);
                    turn_epoch_w.fetch_add(1, Ordering::SeqCst);
                    let _ = call_rpc(&stdin_w, &pending_w, json!({ "type": "abort" }), 1500).await;
                    break;
                }
            }
        }
        for (_, tx) in pending_w.lock().await.drain() {
            let _ =
                tx.send(json!({ "type": "response", "success": false, "error": "driver closed" }));
        }
    });

    // Reader loop
    let last_prompt_outcome: Arc<Mutex<(String, Option<String>)>> =
        Arc::new(Mutex::new(("completed".to_string(), None)));
    let settle_check_in_flight = Arc::new(AtomicBool::new(false));
    tokio::spawn(async move {
        let mut reasm = ChunkReassembler::new();
        let mut queue: std::collections::VecDeque<Value> = early.into();
        loop {
            let raw: Value = if let Some(v) = queue.pop_front() {
                v
            } else {
                let mut line = Vec::new();
                let n = match tokio::io::AsyncBufReadExt::read_until(&mut reader, b'\n', &mut line)
                    .await
                {
                    Ok(n) => n,
                    Err(_) => break,
                };
                if n == 0 {
                    break;
                }
                if line.len() > 64 * 1024 * 1024 {
                    continue;
                }
                if line.iter().all(|b| b.is_ascii_whitespace()) {
                    continue;
                }
                let v: Value = match serde_json::from_slice(&line) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                v
            };
            let complete = reasm.push(&raw);
            let Some(f) = complete else { continue };
            let ftype = f.get("type").and_then(Value::as_str).unwrap_or("");
            match ftype {
                "response" => {
                    if let Some(id) = f.get("id").and_then(Value::as_str)
                        && let Some(tx) = pending.lock().await.remove(id)
                    {
                        let _ = tx.send(f);
                        continue;
                    }
                }
                "message_update" => {
                    if let Some(evt) = f.get("assistantMessageEvent") {
                        let kind = evt.get("type").and_then(Value::as_str).unwrap_or("");
                        if let Some(d) = evt.get("delta").and_then(Value::as_str) {
                            if kind == "text_delta" {
                                let _ = ev_tx.send(AgentEvent::TextDelta(d.to_string()));
                            } else if kind == "thinking_delta" {
                                let _ = ev_tx.send(AgentEvent::ThoughtDelta(d.to_string()));
                            }
                        }
                    }
                }
                "message_end" => {
                    if let Some(msg) = f.get("message")
                        && msg.get("role").and_then(Value::as_str) == Some("assistant")
                    {
                        let (text, tokens) = extract_assistant_text(msg);
                        if !text.is_empty() {
                            let _ = ev_tx.send(AgentEvent::AssistantMessage {
                                text,
                                tokens,
                                cost_usd: 0.0,
                            });
                        }
                    }
                }
                "tool_execution_start" => {
                    let _ = ev_tx.send(AgentEvent::ToolStart {
                        id: f
                            .get("toolCallId")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        name: f
                            .get("toolName")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown")
                            .to_string(),
                        args: f.get("args").cloned().unwrap_or(Value::Null),
                    });
                }
                "tool_execution_end" => {
                    let res_str = serde_json::to_string(f.get("result").unwrap_or(&Value::Null))
                        .unwrap_or_default();
                    let is_err = f.get("isError").and_then(Value::as_bool).unwrap_or(false);
                    let _ = ev_tx.send(AgentEvent::ToolEnd {
                        id: f
                            .get("toolCallId")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        name: f
                            .get("toolName")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown")
                            .to_string(),
                        is_error: is_err,
                        preview: crate::types::truncate_chars(&res_str, TOOL_PREVIEW_MAX_CHARS),
                    });
                }
                "command_output" => {
                    if let Some(t) = f.get("text").and_then(Value::as_str)
                        && !t.trim().is_empty()
                    {
                        let _ = ev_tx.send(AgentEvent::AssistantMessage {
                            text: t.to_string(),
                            tokens: 0,
                            cost_usd: 0.0,
                        });
                    }
                }
                "todo_updated" => {
                    let items = f.get("todos").cloned().unwrap_or_else(|| {
                        f.get("data")
                            .and_then(|d| d.get("todos"))
                            .cloned()
                            .unwrap_or(Value::Null)
                    });
                    let _ = ev_tx.send(AgentEvent::PlanUpdated { items });
                }
                "extension_ui_request" => {
                    let _ = ev_tx.send(AgentEvent::UiRequest {
                        id: f
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        method: f
                            .get("method")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        params: f.clone(),
                    });
                }
                "prompt_result" => {
                    let settled_epoch = turn_epoch.fetch_add(1, Ordering::SeqCst) + 1;
                    let st = f
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("completed")
                        .to_string();
                    let err = f.get("error").and_then(|e| {
                        if e.is_null() {
                            None
                        } else if let Some(s) = e.as_str() {
                            Some(s.to_string())
                        } else {
                            Some(
                                e.get("message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("unknown error")
                                    .to_string(),
                            )
                        }
                    });
                    *last_prompt_outcome.lock().await = (st.clone(), err.clone());
                    if !closing.load(Ordering::SeqCst)
                        && f.get("sessionSettled")
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                    {
                        last_settled_epoch.store(settled_epoch, Ordering::SeqCst);
                        let pid = f.get("id").and_then(Value::as_str).map(|s| s.to_string());
                        let stdin_c = stdin_shared.clone();
                        let pending_c = pending.clone();
                        let ev_tx_c = ev_tx.clone();
                        let epoch_c = turn_epoch.clone();
                        let closing_c = closing.clone();
                        let baseline_c = stats_baseline.clone();
                        tokio::spawn(async move {
                            if let Some(usage_ev) =
                                query_omp_session_stats(&stdin_c, &pending_c, &baseline_c).await
                                && !closing_c.load(Ordering::SeqCst)
                            {
                                let _ = ev_tx_c.send(usage_ev);
                            }
                            if !closing_c.load(Ordering::SeqCst)
                                && epoch_c.load(Ordering::SeqCst) == settled_epoch
                            {
                                let _ = ev_tx_c.send(AgentEvent::TurnSettled {
                                    status: st,
                                    error: err,
                                    prompt_id: pid,
                                });
                            }
                        });
                    }
                }
                "session_settled"
                    if !closing.load(Ordering::SeqCst)
                        && settle_check_in_flight
                            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok() =>
                {
                    let expected_epoch = turn_epoch.load(Ordering::SeqCst);
                    if expected_epoch > 0
                        && last_settled_epoch.load(Ordering::SeqCst) == expected_epoch
                    {
                        settle_check_in_flight.store(false, Ordering::SeqCst);
                        continue;
                    }
                    let stdin_c = stdin_shared.clone();
                    let pending_c = pending.clone();
                    let ev_tx_c = ev_tx.clone();
                    let outcome_c = last_prompt_outcome.clone();
                    let flag_c = settle_check_in_flight.clone();
                    let epoch_c = turn_epoch.clone();
                    let closing_c = closing.clone();
                    let settled_epoch_c = last_settled_epoch.clone();
                    let baseline_c = stats_baseline.clone();
                    tokio::spawn(async move {
                        struct ResetFlag(Arc<AtomicBool>);
                        impl Drop for ResetFlag {
                            fn drop(&mut self) {
                                self.0.store(false, Ordering::SeqCst);
                            }
                        }
                        let _reset_guard = ResetFlag(flag_c);
                        let st =
                            call_rpc(&stdin_c, &pending_c, json!({ "type": "get_state" }), 8000)
                                .await;
                        let confirmed = match st {
                            Ok(v) => {
                                if v.get("success").and_then(Value::as_bool) == Some(false) {
                                    false
                                } else {
                                    let d = v.get("data").cloned().unwrap_or(v);
                                    let flag = |k: &str| {
                                        d.get(k).and_then(Value::as_bool).unwrap_or(false)
                                    };
                                    let q = d
                                        .get("queuedMessageCount")
                                        .and_then(Value::as_i64)
                                        .unwrap_or(0);
                                    d.get("isSettled").and_then(Value::as_bool).unwrap_or(true)
                                        && !flag("hasPendingAsyncWork")
                                        && !flag("isStreaming")
                                        && !flag("isCompacting")
                                        && q == 0
                                }
                            }
                            Err(e) => e.code == "TIMEOUT",
                        };
                        if confirmed
                            && !closing_c.load(Ordering::SeqCst)
                            && epoch_c.load(Ordering::SeqCst) == expected_epoch
                            && (expected_epoch == 0
                                || settled_epoch_c.swap(expected_epoch, Ordering::SeqCst)
                                    != expected_epoch)
                        {
                            if let Some(usage_ev) =
                                query_omp_session_stats(&stdin_c, &pending_c, &baseline_c).await
                                && !closing_c.load(Ordering::SeqCst)
                            {
                                let _ = ev_tx_c.send(usage_ev);
                            }
                            if !closing_c.load(Ordering::SeqCst)
                                && epoch_c.load(Ordering::SeqCst) == expected_epoch
                            {
                                let (st, err) = outcome_c.lock().await.clone();
                                let _ = ev_tx_c.send(AgentEvent::TurnSettled {
                                    status: st,
                                    error: err,
                                    prompt_id: None,
                                });
                            }
                        }
                    });
                }
                _ => {}
            }
        }
        // Child exited or stdout EOF
        turn_epoch.fetch_add(1, Ordering::SeqCst);
        let code = wait_exit.await;
        let tail = stderr_tail.lock().await.to_tail_string();
        let _ = ev_tx.send(AgentEvent::Exited {
            code,
            stderr_tail: tail,
        });
    });

    Ok(DriverHandle {
        tx: cmd_tx,
        events: ev_rx,
        pgid,
        thread_id,
        driver_kind: "omp-rpc".into(),
        closing: closing_h,
    })
}

async fn spawn_acp(spec: &SpawnDriverSpec) -> RpcResult<DriverHandle> {
    validate_driver_binary(
        &spec.driver_kind,
        spec.driver_command.as_deref(),
        spec.server_default_omp.as_deref(),
        spec.allow_custom_binary,
    )?;
    let cwd = PathBuf::from(&spec.cwd);
    let raw_cmd = spec
        .driver_command
        .clone()
        .unwrap_or_else(|| "claude-code-acp".into());
    let parts: Vec<String> = raw_cmd.split_whitespace().map(|s| s.to_string()).collect();
    if parts.is_empty() {
        return Err(RpcError::invalid("empty ACP driver command"));
    }
    let program = parts[0].clone();
    let mut args = parts[1..].to_vec();
    args.retain(|a| a != "--");

    let mut child = make_command(&program, &args, &cwd, &spec.env_extra)
        .spawn()
        .map_err(|e| {
            RpcError::new(
                "INFRA_ERROR",
                format!("failed to spawn ACP agent '{}': {}", program, e),
            )
            .with_reason("acp_spawn_failed")
        })?;
    let pgid = child.id().unwrap_or(0) as i32;
    let stdin = child.stdin.take().unwrap();
    let reader = BufReader::new(child.stdout.take().unwrap());
    let stderr = child.stderr.take().unwrap();
    let stderr_tail = spawn_stderr_tail_reader(stderr);

    let handle = match start_acp_on_streams(
        reader,
        stdin,
        stderr_tail,
        AcpStartConfig {
            cwd: spec.cwd.clone(),
            resume_thread_id: spec.resume_thread_id.clone(),
            driver_kind: spec.driver_kind.clone(),
            model: spec.model.clone(),
            thinking_level: spec.thinking_level.clone(),
            pgid,
            mcp_servers: spec.mcp_servers.clone(),
        },
    )
    .await
    {
        Ok(h) => h,
        Err(e) => {
            #[cfg(unix)]
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
            let _ = child.kill().await;
            return Err(e);
        }
    };

    // Reap child exit in background once handshake succeeded (reader loop only observes stdout EOF).
    tokio::spawn(async move {
        let _ = child.wait().await;
    });

    Ok(handle)
}

struct AcpStartConfig {
    cwd: String,
    resume_thread_id: Option<String>,
    driver_kind: String,
    model: Option<String>,
    thinking_level: Option<String>,
    pgid: i32,
    mcp_servers: Vec<Value>,
}

async fn start_acp_on_streams<R, W>(
    mut reader: R,
    stdin: W,
    stderr_tail: Arc<Mutex<TailBuffer>>,
    config: AcpStartConfig,
) -> RpcResult<DriverHandle>
where
    R: AsyncBufRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let AcpStartConfig {
        cwd,
        resume_thread_id,
        driver_kind,
        model,
        thinking_level,
        pgid,
        mcp_servers,
    } = config;
    let stdin_shared: StdinShared<W> = Arc::new(tokio::sync::Mutex::new(stdin));
    let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<DriverCmd>();
    let (ev_tx, ev_rx) = mpsc::unbounded_channel::<AgentEvent>();
    let ev_tx_w = ev_tx.clone();
    let active_prompt: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let parent_session_id: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let acp_usage_baseline = Arc::new(Mutex::new(AcpUsageBaseline::default()));

    // Reader
    let cwd_for_fs = cwd.clone();
    let pending_r = pending.clone();
    let stdin_for_r = stdin_shared.clone();
    let stderr_for_r = stderr_tail.clone();
    let active_prompt_r = active_prompt.clone();
    let parent_session_r = parent_session_id.clone();
    let acp_usage_r = acp_usage_baseline.clone();
    tokio::spawn(async move {
        loop {
            let mut line = Vec::new();
            let n =
                match tokio::io::AsyncBufReadExt::read_until(&mut reader, b'\n', &mut line).await {
                    Ok(n) => n,
                    Err(_) => break,
                };
            if n == 0 {
                break;
            }
            let Ok(f): serde_json::Result<Value> = serde_json::from_slice(&line) else {
                continue;
            };
            if f.get("method").is_none() {
                if let Some(id) = f.get("id") {
                    let matched_prompt = {
                        let mut ap = active_prompt_r.lock().await;
                        if ap.as_ref() == Some(id) {
                            ap.take();
                            true
                        } else {
                            false
                        }
                    };
                    if matched_prompt {
                        let is_err = f.get("error").is_some();
                        let status = if is_err {
                            "failed".to_string()
                        } else {
                            f.get("result")
                                .and_then(|r| r.get("stopReason"))
                                .and_then(Value::as_str)
                                .unwrap_or("end_turn")
                                .to_string()
                        };
                        let err = if is_err {
                            Some(f["error"].to_string())
                        } else {
                            None
                        };
                        let pid_str = id
                            .as_str()
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| id.to_string());
                        let _ = ev_tx.send(AgentEvent::TurnSettled {
                            status,
                            error: err,
                            prompt_id: Some(pid_str),
                        });
                        continue;
                    }
                    let key = id
                        .as_str()
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| id.to_string());
                    if let Some(tx) = pending_r.lock().await.remove(&key) {
                        let _ = tx.send(f);
                    }
                }
                continue;
            }
            let method = f.get("method").and_then(Value::as_str).unwrap_or("");
            match method {
                "session/update" => {
                    let upd = f
                        .get("params")
                        .and_then(|p| p.get("update"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let kind = upd
                        .get("sessionUpdate")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    match kind {
                        "agent_message_chunk" => {
                            if let Some(t) = upd
                                .get("content")
                                .and_then(|c| c.get("text"))
                                .and_then(Value::as_str)
                            {
                                let _ = ev_tx.send(AgentEvent::TextDelta(t.to_string()));
                            }
                        }
                        "agent_thought_chunk" => {
                            if let Some(t) = upd
                                .get("content")
                                .and_then(|c| c.get("text"))
                                .and_then(Value::as_str)
                            {
                                let _ = ev_tx.send(AgentEvent::ThoughtDelta(t.to_string()));
                            }
                        }
                        "tool_call" => {
                            let _ = ev_tx.send(AgentEvent::ToolStart {
                                id: upd
                                    .get("toolCallId")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                                name: upd
                                    .get("title")
                                    .and_then(Value::as_str)
                                    .unwrap_or("tool")
                                    .to_string(),
                                args: upd.get("rawInput").cloned().unwrap_or(Value::Null),
                            });
                        }
                        "tool_call_update" => {
                            if let Some(st) = upd.get("status").and_then(Value::as_str)
                                && (st == "completed" || st == "failed")
                            {
                                let _ = ev_tx.send(AgentEvent::ToolEnd {
                                    id: upd
                                        .get("toolCallId")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string(),
                                    name: upd
                                        .get("title")
                                        .and_then(Value::as_str)
                                        .unwrap_or("tool")
                                        .to_string(),
                                    is_error: st == "failed",
                                    preview: extract_acp_tool_preview(&upd),
                                });
                            }
                        }
                        "plan" => {
                            let _ = ev_tx.send(AgentEvent::PlanUpdated {
                                items: upd.get("entries").cloned().unwrap_or(Value::Null),
                            });
                        }
                        "usage_update" => {
                            let update_sid = f
                                .get("params")
                                .and_then(|p| p.get("sessionId"))
                                .and_then(Value::as_str);
                            let is_subagent = upd
                                .get("isSubagent")
                                .and_then(Value::as_bool)
                                .unwrap_or(false)
                                || upd.get("parentSessionId").is_some();
                            let parent_sid = parent_session_r.lock().await.clone();
                            let foreign_session = matches!(
                                (parent_sid.as_deref(), update_sid),
                                (Some(parent), Some(sid)) if !sid.is_empty() && sid != parent
                            );
                            if !is_subagent && !foreign_session {
                                let mut baseline = acp_usage_r.lock().await;
                                if let Some(usage_ev) = parse_acp_usage_update(&upd, &mut baseline)
                                {
                                    let _ = ev_tx.send(usage_ev);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                "session/request_permission" => {
                    let id = f.get("id").cloned().unwrap_or(Value::Null);
                    let params = f.get("params").cloned().unwrap_or(Value::Null);
                    let _ = ev_tx.send(AgentEvent::UiRequest {
                        id: id.to_string(),
                        method: "acp_permission".into(),
                        params: json!({ "rawId": id, "acp": params }),
                    });
                }
                "fs/read_text_file" => {
                    let id = f.get("id").cloned().unwrap_or(Value::Null);
                    let path = f
                        .get("params")
                        .and_then(|p| p.get("path"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let cwd_owned = cwd_for_fs.clone();
                    let path_owned = path.to_string();
                    let read_res = tokio::task::spawn_blocking(move || {
                        read_workspace_file(&cwd_owned, &path_owned)
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("read task failed: {}", e)));
                    let resp = match read_res {
                        Ok(s) => json!({ "jsonrpc": "2.0", "id": id, "result": { "content": s } }),
                        Err(e) => {
                            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32001, "message": e } })
                        }
                    };
                    let _ = write_line_stdin(&stdin_for_r, &resp).await;
                }
                "fs/write_text_file" => {
                    let id = f.get("id").cloned().unwrap_or(Value::Null);
                    let params = f.get("params").cloned().unwrap_or(Value::Null);
                    let path = params.get("path").and_then(Value::as_str).unwrap_or("");
                    let content = params.get("content").and_then(Value::as_str).unwrap_or("");
                    let _ = ev_tx.send(AgentEvent::UiRequest {
                        id: id.to_string(), method: "acp_fs_write".into(),
                        params: json!({ "rawId": id, "path": path, "content": content, "cwd": cwd_for_fs.clone() }),
                    });
                }
                _ => {
                    if let Some(id) = f.get("id") {
                        let resp = json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "method not supported by workstation-server" } });
                        let _ = write_line_stdin(&stdin_for_r, &resp).await;
                    }
                }
            }
        }
        *active_prompt_r.lock().await = None;
        let tail = stderr_for_r.lock().await.to_tail_string();
        let _ = ev_tx.send(AgentEvent::Exited {
            code: -1,
            stderr_tail: tail,
        });
    });

    let (thread_id, session_result, prompt_caps): (String, Value, AcpPromptCapabilities) = async {
        let init = json!({ "jsonrpc": "2.0", "method": "initialize", "params": {
            "protocolVersion": 1,
            "clientCapabilities": { "fs": { "readTextFile": true, "writeTextFile": true }, "terminal": false }
        } });
        let init_r = call_rpc(&stdin_shared, &pending, init, 30_000).await?;
        if let Some(err) = init_r.get("error") {
            return Err(RpcError::new("INFRA_ERROR", format!("ACP initialize failed: {}", err)));
        }
        let caps_val = init_r
            .get("result")
            .and_then(|r| r.get("agentCapabilities"))
            .and_then(|c| c.get("promptCapabilities"));
        let prompt_caps = AcpPromptCapabilities {
            image: caps_val
                .and_then(|p| p.get("image"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            embedded_context: caps_val
                .and_then(|p| p.get("embeddedContext"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };

        let (sid, session_result) = if let Some(sid) = resume_thread_id.filter(|s| !s.is_empty()) {
            let load = json!({ "jsonrpc": "2.0", "method": "session/load", "params": { "sessionId": sid, "cwd": cwd, "mcpServers": mcp_servers } });
            match call_rpc(&stdin_shared, &pending, load, 30_000).await {
                Ok(r) if r.get("error").is_none() => {
                    let result = r.get("result").cloned().unwrap_or(Value::Null);
                    (sid, result)
                }
                _ => {
                    let new_s = json!({ "jsonrpc": "2.0", "method": "session/new", "params": { "cwd": cwd, "mcpServers": mcp_servers } });
                    let r = call_rpc(&stdin_shared, &pending, new_s, 30_000).await?;
                    let result = r.get("result").cloned().unwrap_or(Value::Null);
                    let sid = result.get("sessionId").and_then(Value::as_str).unwrap_or(&new_id("acp_sess")).to_string();
                    (sid, result)
                }
            }
        } else {
            let new_s = json!({ "jsonrpc": "2.0", "method": "session/new", "params": { "cwd": cwd, "mcpServers": mcp_servers } });
            let r = call_rpc(&stdin_shared, &pending, new_s, 30_000).await?;
            let result = r.get("result").cloned().unwrap_or(Value::Null);
            let sid = result.get("sessionId").and_then(Value::as_str).unwrap_or(&new_id("acp_sess")).to_string();
            (sid, result)
        };
        Ok((sid, session_result, prompt_caps))
    }.await?;
    *parent_session_id.lock().await = Some(thread_id.clone());

    apply_acp_initial_model_and_thinking(
        &stdin_shared,
        &pending,
        &thread_id,
        &session_result,
        model.as_deref(),
        thinking_level.as_deref(),
    )
    .await;

    // Writer + prompt forwarder
    {
        let stdin_w = stdin_shared.clone();
        let session_id = thread_id.clone();
        let active_p = active_prompt.clone();
        tokio::spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    DriverCmd::Prompt {
                        text,
                        attachments,
                        reply,
                        ..
                    } => {
                        let rid = Value::String(new_id("acp_p"));
                        let (blocks, downgrade_notes) =
                            build_acp_content_blocks(&text, &attachments, prompt_caps);
                        if !downgrade_notes.is_empty() {
                            let _ = ev_tx_w.send(AgentEvent::SystemNotice {
                                kind: "acp_capability_downgrade".into(),
                                message: downgrade_notes.join("; "),
                                metadata: json!({
                                    "imageSupported": prompt_caps.image,
                                    "embeddedContextSupported": prompt_caps.embedded_context,
                                    "notes": downgrade_notes,
                                }),
                            });
                        }
                        let mut f_c = json!({ "jsonrpc": "2.0", "method": "session/prompt", "params": { "sessionId": session_id, "prompt": blocks } });
                        f_c.as_object_mut()
                            .unwrap()
                            .insert("id".into(), rid.clone());
                        // Record active prompt BEFORE writing so fast responses cannot race ahead; ack caller immediately
                        // upon successful stdin delivery (ACP turn completion arrives asynchronously as TurnSettled).
                        *active_p.lock().await = Some(rid);
                        match write_line_stdin(&stdin_w, &f_c).await {
                            Ok(()) => {
                                let _ = reply.send(Ok(json!({ "accepted": true })));
                            }
                            Err(e) => {
                                *active_p.lock().await = None;
                                let _ = reply.send(Err(e));
                            }
                        }
                    }
                    DriverCmd::Steer {
                        text: _,
                        attachments: _,
                        reply,
                    } => {
                        // ACP v1 has no mid-turn steer primitive; do NOT write a duplicate session/prompt here.
                        // Return Ok(false) so Supervisor enqueues the message as a follow-up prompt for the next turn.
                        let _ = reply.send(Ok(false));
                    }
                    DriverCmd::Interrupt { reply } => {
                        let f = json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session_id } });
                        let _ = write_line_stdin(&stdin_w, &f).await;
                        let _ = reply.send(Ok(()));
                    }
                    DriverCmd::ReplyUi { id, payload } => {
                        let f = json!({ "jsonrpc": "2.0", "id": id, "result": payload });
                        let _ = write_line_stdin(&stdin_w, &f).await;
                    }
                    DriverCmd::ReplyAcp { id, result } => {
                        let f = json!({ "jsonrpc": "2.0", "id": id, "result": result });
                        let _ = write_line_stdin(&stdin_w, &f).await;
                    }
                    DriverCmd::ReplyAcpError { id, code, message } => {
                        let f = json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } });
                        let _ = write_line_stdin(&stdin_w, &f).await;
                    }
                    DriverCmd::Close => {
                        let f = json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session_id } });
                        let _ = write_line_stdin(&stdin_w, &f).await;
                        break;
                    }
                }
            }
        });
    }

    Ok(DriverHandle {
        tx: cmd_tx,
        events: ev_rx,
        pgid,
        thread_id,
        driver_kind,
        closing: Arc::new(AtomicBool::new(false)),
    })
}

pub(crate) fn find_acp_config_id_by_category(
    config_options: &[Value],
    category: &str,
) -> Option<String> {
    config_options.iter().find_map(|opt| {
        let cat = opt.get("category").and_then(Value::as_str)?;
        if cat == category {
            opt.get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        } else {
            None
        }
    })
}

async fn apply_acp_initial_model_and_thinking<W: AsyncWrite + Unpin>(
    stdin_shared: &StdinShared<W>,
    pending: &PendingMap,
    session_id: &str,
    session_result: &Value,
    model: Option<&str>,
    thinking_level: Option<&str>,
) {
    let model = model
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"));
    let thinking = thinking_level
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"));
    if model.is_none() && thinking.is_none() {
        return;
    }

    let mut config_options = session_result
        .get("configOptions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    if !config_options.is_empty() {
        if let Some(m) = model
            && let Some(config_id) = find_acp_config_id_by_category(&config_options, "model")
        {
            let req = json!({
                "jsonrpc": "2.0",
                "method": "session/set_config_option",
                "params": {
                    "sessionId": session_id,
                    "configId": config_id,
                    "value": m,
                }
            });
            match call_rpc(stdin_shared, pending, req, 15_000).await {
                Ok(resp) if resp.get("error").is_none() => {
                    if let Some(updated) = resp
                        .get("result")
                        .and_then(|r| r.get("configOptions"))
                        .and_then(Value::as_array)
                    {
                        config_options = updated.clone();
                    }
                }
                Ok(resp) => {
                    eprintln!(
                        "[workstation-server] ACP session/set_config_option(model) returned error for session {} (model={}): {}",
                        session_id,
                        m,
                        resp.get("error").cloned().unwrap_or(Value::Null)
                    );
                }
                Err(e) => {
                    eprintln!(
                        "[workstation-server] ACP session/set_config_option(model) failed for session {} (model={}): {}",
                        session_id, m, e.message
                    );
                }
            }
        }
        if let Some(level) = thinking
            && let Some(config_id) =
                find_acp_config_id_by_category(&config_options, "thought_level")
        {
            let req = json!({
                "jsonrpc": "2.0",
                "method": "session/set_config_option",
                "params": {
                    "sessionId": session_id,
                    "configId": config_id,
                    "value": level,
                }
            });
            match call_rpc(stdin_shared, pending, req, 15_000).await {
                Ok(resp) if resp.get("error").is_none() => {}
                Ok(resp) => {
                    eprintln!(
                        "[workstation-server] ACP session/set_config_option(thought_level) returned error for session {} (level={}): {}",
                        session_id,
                        level,
                        resp.get("error").cloned().unwrap_or(Value::Null)
                    );
                }
                Err(e) => {
                    eprintln!(
                        "[workstation-server] ACP session/set_config_option(thought_level) failed for session {} (level={}): {}",
                        session_id, level, e.message
                    );
                }
            }
        }
    } else if session_result.get("models").is_some_and(Value::is_object)
        && let Some(m) = model
    {
        let req = json!({
            "jsonrpc": "2.0",
            "method": "session/set_model",
            "params": {
                "sessionId": session_id,
                "modelId": m,
            }
        });
        match call_rpc(stdin_shared, pending, req, 15_000).await {
            Ok(resp) if resp.get("error").is_none() => {}
            Ok(resp) => {
                eprintln!(
                    "[workstation-server] ACP legacy session/set_model returned error for session {} (model={}): {}",
                    session_id,
                    m,
                    resp.get("error").cloned().unwrap_or(Value::Null)
                );
            }
            Err(e) => {
                eprintln!(
                    "[workstation-server] ACP legacy session/set_model failed for session {} (model={}): {}",
                    session_id, m, e.message
                );
            }
        }
    }
}

fn build_omp_images_array(attachments: &[ResolvedAttachment]) -> Vec<Value> {
    attachments
        .iter()
        .filter_map(|att| match att {
            ResolvedAttachment::Image {
                data, mime_type, ..
            } => Some(json!({
                "type": "image",
                "data": data,
                "mimeType": mime_type,
            })),
            _ => None,
        })
        .collect()
}

pub fn build_acp_content_blocks(
    text: &str,
    attachments: &[ResolvedAttachment],
    caps: AcpPromptCapabilities,
) -> (Vec<Value>, Vec<String>) {
    let mut blocks = Vec::new();
    let mut downgrade_notes = Vec::new();
    if !text.is_empty() || attachments.is_empty() {
        blocks.push(json!({ "type": "text", "text": text }));
    }
    for att in attachments {
        match att {
            ResolvedAttachment::Image {
                name,
                mime_type,
                data,
                byte_size,
            } => {
                if caps.image {
                    blocks.push(json!({
                        "type": "image",
                        "data": data,
                        "mimeType": mime_type,
                    }));
                } else {
                    let note = format!(
                        "ACP agent does not support image attachments; downgraded '{}' ({}, {} bytes) to text summary",
                        name, mime_type, byte_size
                    );
                    blocks.push(json!({
                        "type": "text",
                        "text": format!("[Image attachment omitted: {} ({}, {} bytes) — agent lacks image capability]", name, mime_type, byte_size),
                    }));
                    downgrade_notes.push(note);
                }
            }
            ResolvedAttachment::File {
                path,
                name,
                uri,
                mime_type,
                content,
                ..
            } => {
                if caps.embedded_context {
                    blocks.push(json!({
                        "type": "resource",
                        "resource": {
                            "uri": uri,
                            "mimeType": mime_type,
                            "text": content,
                        }
                    }));
                } else {
                    let note = format!(
                        "ACP agent does not support embeddedContext; downgraded '{}' to resource_link",
                        path
                    );
                    blocks.push(json!({
                        "type": "resource_link",
                        "uri": uri,
                        "name": name,
                        "mimeType": mime_type,
                    }));
                    downgrade_notes.push(note);
                }
            }
            ResolvedAttachment::Diff {
                label, uri, patch, ..
            } => {
                if caps.embedded_context {
                    blocks.push(json!({
                        "type": "resource",
                        "resource": {
                            "uri": uri,
                            "mimeType": "text/x-diff",
                            "text": patch,
                        }
                    }));
                } else {
                    let note = format!(
                        "ACP agent does not support embeddedContext; downgraded diff '{}' to text summary",
                        label
                    );
                    let preview = crate::types::truncate_chars(patch, 2000);
                    blocks.push(json!({
                        "type": "text",
                        "text": format!("[Diff attachment summary: {}]\n{}", label, preview),
                    }));
                    downgrade_notes.push(note);
                }
            }
        }
    }
    (blocks, downgrade_notes)
}

pub fn read_workspace_file(root_cwd: &str, req_path: &str) -> Result<String, String> {
    let base =
        std::fs::canonicalize(root_cwd).map_err(|e| format!("invalid workspace cwd: {}", e))?;
    let canon = std::fs::canonicalize(req_path)
        .map_err(|e| format!("cannot resolve path '{}': {}", req_path, e))?;
    if !canon.starts_with(&base) {
        return Err(format!(
            "read outside workspace root denied: {}",
            canon.display()
        ));
    }
    if has_sensitive_dir_component(&canon) {
        return Err("reading sensitive credential directories is forbidden".into());
    }
    let meta = std::fs::metadata(&canon).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if meta.len() > 8 * 1024 * 1024 {
        return Err("file exceeds 8MB read limit".into());
    }
    std::fs::read_to_string(&canon).map_err(|e| e.to_string())
}

pub fn resolve_write_path_in_workspace(root_cwd: &str, req_path: &str) -> Result<PathBuf, String> {
    let base =
        std::fs::canonicalize(root_cwd).map_err(|e| format!("invalid workspace cwd: {}", e))?;
    let raw = PathBuf::from(req_path);
    let target = if raw.is_absolute() {
        raw
    } else {
        base.join(&raw)
    };
    let resolved = if target.symlink_metadata().is_ok() {
        std::fs::canonicalize(&target).map_err(|e| format!("cannot resolve target: {}", e))?
    } else {
        let fname = target
            .file_name()
            .ok_or_else(|| "invalid target file name".to_string())?;
        let parent = target.parent().unwrap_or(&base);
        let pcanon = std::fs::canonicalize(parent)
            .map_err(|e| format!("cannot resolve parent dir: {}", e))?;
        pcanon.join(fname)
    };
    if !resolved.starts_with(&base) {
        return Err(format!(
            "write outside workspace root denied: {}",
            resolved.display()
        ));
    }
    if has_sensitive_dir_component(&resolved) {
        return Err("writing to sensitive credential directories is forbidden".into());
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncWriteExt, duplex};

    fn make_chunk_frames(chunk_id: &str, payload: &Value, parts: usize) -> Vec<Value> {
        let raw = serde_json::to_vec(payload).expect("serialize payload");
        let chunk_size = raw.len().div_ceil(parts);
        let mut frames = Vec::new();
        for (idx, slice) in raw.chunks(chunk_size).enumerate() {
            let data = base64::engine::general_purpose::STANDARD.encode(slice);
            frames.push(json!({
                "type": "rpc_chunk",
                "chunkId": chunk_id,
                "index": idx,
                "count": parts,
                "byteLength": raw.len(),
                "data": data,
            }));
        }
        frames
    }

    async fn read_json_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> Value {
        let mut line = String::new();
        let n = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line))
            .await
            .expect("read_line timed out")
            .expect("read_line failed");
        assert!(n > 0, "unexpected EOF while waiting for JSON line");
        serde_json::from_str(&line).expect("valid JSON line")
    }

    async fn write_json_line<W: AsyncWrite + Unpin>(writer: &mut W, value: &Value) {
        let mut bytes = serde_json::to_vec(value).expect("serialize JSON");
        bytes.push(b'\n');
        writer.write_all(&bytes).await.expect("write JSON line");
        writer.flush().await.expect("flush JSON line");
    }

    async fn next_event(rx: &mut mpsc::UnboundedReceiver<AgentEvent>) -> AgentEvent {
        tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("event recv timed out")
            .expect("event channel closed unexpectedly")
    }

    #[test]
    fn chunk_reassembler_valid_multi_chunk_and_non_chunk_passthrough() {
        let mut reasm = ChunkReassembler::new();

        // Non-chunk passes through directly
        let plain = json!({ "type": "message_update", "delta": "hi" });
        assert_eq!(reasm.push(&plain), Some(plain.clone()));

        // Valid 3-chunk reassembly
        let payload = json!({ "type": "response", "id": "r1", "data": { "text": "hello world from chunks" } });
        let frames = make_chunk_frames("c1", &payload, 3);
        assert_eq!(frames.len(), 3);
        assert_eq!(reasm.push(&frames[0]), None);
        assert_eq!(reasm.push(&frames[1]), None);
        assert_eq!(reasm.push(&frames[2]), Some(payload));
    }

    #[test]
    fn chunk_reassembler_rejects_out_of_order_bounds_and_resets_cleanly() {
        let mut reasm = ChunkReassembler::new();
        let payload = json!({ "type": "event", "n": 42 });
        let frames = make_chunk_frames("c_ord", &payload, 2);

        // Out-of-order: index 1 before index 0
        assert_eq!(reasm.push(&frames[1]), None);
        // Valid sequence after reset works
        assert_eq!(reasm.push(&frames[0]), None);
        assert_eq!(reasm.push(&frames[1]), Some(payload.clone()));

        // Out-of-order mid-sequence (0 then 2 of 3)
        let frames3 = make_chunk_frames("c_mid", &payload, 3);
        assert_eq!(reasm.push(&frames3[0]), None);
        assert_eq!(reasm.push(&frames3[2]), None);

        // Mismatched chunkId mid-sequence resets state
        let other = make_chunk_frames("c_other", &payload, 2);
        assert_eq!(reasm.push(&frames[0]), None);
        assert_eq!(reasm.push(&other[1]), None);

        // Count bounds: < 2 and > 512 rejected
        let count_one = json!({
            "type": "rpc_chunk", "chunkId": "b1", "index": 0, "count": 1, "byteLength": 2, "data": "e30="
        });
        assert_eq!(reasm.push(&count_one), None);
        let count_too_big = json!({
            "type": "rpc_chunk", "chunkId": "b2", "index": 0, "count": 513, "byteLength": 2, "data": "e30="
        });
        assert_eq!(reasm.push(&count_too_big), None);

        // Byte-length bound: > 64 MiB rejected
        let bytes_too_big = json!({
            "type": "rpc_chunk",
            "chunkId": "b3",
            "index": 0,
            "count": 2,
            "byteLength": (64 * 1024 * 1024) + 1,
            "data": "e30="
        });
        assert_eq!(reasm.push(&bytes_too_big), None);

        // Non-chunk mid-sequence resets partial chunk and passes through
        assert_eq!(reasm.push(&frames[0]), None);
        let ping = json!({ "type": "ping" });
        assert_eq!(reasm.push(&ping), Some(ping));
        // Stale chunk 1 after reset is rejected
        assert_eq!(reasm.push(&frames[1]), None);

        // Fresh sequence still succeeds after all rejections/resets
        assert_eq!(reasm.push(&other[0]), None);
        assert_eq!(reasm.push(&other[1]), Some(payload));
    }

    #[test]
    fn extract_assistant_text_handles_string_array_and_usage_variants() {
        let m1 = json!({
            "content": "hello",
            "usage": { "totalTokens": 123 }
        });
        assert_eq!(extract_assistant_text(&m1), ("hello".into(), 123));

        let m2 = json!({
            "content": [
                { "type": "thinking", "text": "ignored" },
                { "type": "text", "text": "part1 " },
                { "type": "text", "text": "part2" }
            ],
            "usageTokens": { "total_tokens": 456 }
        });
        assert_eq!(extract_assistant_text(&m2), ("part1 part2".into(), 456));

        let m3 = json!({});
        assert_eq!(extract_assistant_text(&m3), ("".into(), 0));
    }

    #[test]
    fn validate_driver_binary_with_enforces_allowlists_and_rejects_bad_inputs() {
        // Null byte and empty command always rejected, even when allow_custom_binary is true
        let err =
            validate_driver_binary_with("omp-rpc", Some("omp\0evil"), None, true, &[]).unwrap_err();
        assert_eq!(
            err.reason_code.as_deref(),
            Some("driver_binary_not_allowed")
        );
        let err = validate_driver_binary_with("omp-rpc", Some("   "), None, true, &[]).unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");

        // Custom binary bypass
        assert!(
            validate_driver_binary_with(
                "custom-kind",
                Some("/tmp/my-agent --flag"),
                None,
                true,
                &[]
            )
            .is_ok()
        );

        // omp-rpc allowlist rules
        assert!(validate_driver_binary_with("omp-rpc", None, None, false, &[]).is_ok());
        assert!(validate_driver_binary_with("omp-rpc", Some("omp"), None, false, &[]).is_ok());
        assert!(
            validate_driver_binary_with(
                "omp-rpc",
                Some("/opt/tern/omp"),
                Some("/opt/tern/omp"),
                false,
                &[]
            )
            .is_ok()
        );
        let err = validate_driver_binary_with("omp-rpc", Some("/tmp/evil-omp"), None, false, &[])
            .unwrap_err();
        assert_eq!(
            err.reason_code.as_deref(),
            Some("driver_binary_not_allowed")
        );

        // Non-allowlisted driver kinds
        let err = validate_driver_binary_with("shell-exec", None, None, false, &[]).unwrap_err();
        assert_eq!(err.reason_code.as_deref(), Some("driver_kind_not_allowed"));
        let err = validate_driver_binary_with("acp-v99", None, None, false, &[]).unwrap_err();
        assert_eq!(err.reason_code.as_deref(), Some("driver_kind_not_allowed"));

        // Builtin ACP binaries
        for bin in ALLOWED_ACP_BINARIES {
            assert!(validate_driver_binary_with("acp-v1", Some(bin), None, false, &[]).is_ok());
        }
        assert!(validate_driver_binary_with("acp", None, None, false, &[]).is_ok());

        // Path to builtin ACP binary rejected unless explicitly in extra allowlist
        let err = validate_driver_binary_with(
            "acp-v1",
            Some("/usr/local/bin/claude-code-acp"),
            None,
            false,
            &[],
        )
        .unwrap_err();
        assert_eq!(
            err.reason_code.as_deref(),
            Some("driver_binary_not_allowed")
        );

        // Extra allowlist entry permits exact match (including full path)
        assert!(
            validate_driver_binary_with(
                "acp-v1",
                Some("/opt/custom/my-acp"),
                None,
                false,
                &[" /opt/custom/my-acp ", "other-acp"],
            )
            .is_ok()
        );

        // Custom arguments rejected for non-local ACP sessions
        let err = validate_driver_binary_with(
            "acp-v1",
            Some("claude-code-acp --dangerously-skip-permissions"),
            None,
            false,
            &[],
        )
        .unwrap_err();
        assert_eq!(
            err.reason_code.as_deref(),
            Some("driver_binary_not_allowed")
        );
    }

    #[test]
    fn sanitize_env_from_strips_pi_and_omp_prefixes_and_appends_defaults_and_extra() {
        let base = vec![
            ("PATH", "/usr/bin"),
            ("HOME", "/home/tester"),
            ("PI_API_KEY", "secret1"),
            ("OMP_SESSION_TOKEN", "secret2"),
            ("KEEP_PI_INSIDE", "ok"),
        ];
        let mut extra = HashMap::new();
        extra.insert("CUSTOM_VAR".to_string(), "42".to_string());

        let sanitized = sanitize_env_from(base, &extra);
        let map: HashMap<String, String> = sanitized.into_iter().collect();

        assert_eq!(map.get("PATH").map(String::as_str), Some("/usr/bin"));
        assert_eq!(map.get("HOME").map(String::as_str), Some("/home/tester"));
        assert_eq!(map.get("KEEP_PI_INSIDE").map(String::as_str), Some("ok"));
        assert!(!map.contains_key("PI_API_KEY"));
        assert!(!map.contains_key("OMP_SESSION_TOKEN"));
        assert_eq!(
            map.get("GIT_TERMINAL_PROMPT").map(String::as_str),
            Some("0")
        );
        assert_eq!(map.get("GIT_PAGER").map(String::as_str), Some("cat"));
        assert_eq!(map.get("CUSTOM_VAR").map(String::as_str), Some("42"));
    }

    #[test]
    fn resolve_omp_bin_with_follows_explicit_tern_and_path_fallback_order() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();

        // Create explicit binary
        let explicit_bin = root.join("custom-omp");
        std::fs::write(&explicit_bin, "#!/bin/sh\n").unwrap();

        // Create PATH directory with omp and named-omp
        let path_dir = root.join("bin");
        std::fs::create_dir_all(&path_dir).unwrap();
        let path_omp = path_dir.join("omp");
        let path_named = path_dir.join("my-omp");
        std::fs::write(&path_omp, "#!/bin/sh\n").unwrap();
        std::fs::write(&path_named, "#!/bin/sh\n").unwrap();

        // Create Tern managed binary under fake HOME
        let home_dir = root.join("home");
        let tern_omp = home_dir.join("Library/Application Support/Tern/omp/bin/omp");
        std::fs::create_dir_all(tern_omp.parent().unwrap()).unwrap();
        std::fs::write(&tern_omp, "#!/bin/sh\n").unwrap();

        let path_str = path_dir.to_string_lossy().into_owned();

        // 1. Explicit full path wins
        let resolved = resolve_omp_bin_with(
            Some(explicit_bin.to_str().unwrap()),
            Some(&home_dir),
            Some(&path_str),
        )
        .unwrap();
        assert_eq!(resolved, explicit_bin.to_string_lossy());

        // 2. Explicit bare name resolves via PATH
        let resolved =
            resolve_omp_bin_with(Some("my-omp"), Some(&home_dir), Some(&path_str)).unwrap();
        assert_eq!(resolved, path_named.to_string_lossy());

        // 3. Explicit missing binary errors (does not fall back to Tern or PATH omp)
        let err = resolve_omp_bin_with(Some("missing-omp"), Some(&home_dir), Some(&path_str))
            .unwrap_err();
        assert_eq!(err.code, "INFRA_ERROR");
        assert_eq!(err.reason_code.as_deref(), Some("omp_binary_not_found"));

        // 4. No explicit: Tern managed path preferred over PATH
        let resolved = resolve_omp_bin_with(None, Some(&home_dir), Some(&path_str)).unwrap();
        assert_eq!(resolved, tern_omp.to_string_lossy());

        // 5. No Tern managed path: falls back to PATH/omp
        let empty_home = root.join("empty-home");
        let resolved = resolve_omp_bin_with(None, Some(&empty_home), Some(&path_str)).unwrap();
        assert_eq!(resolved, path_omp.to_string_lossy());

        // 6. Neither exists: returns omp_binary_not_found
        let err = resolve_omp_bin_with(None, Some(&empty_home), Some("/nonexistent-dir-xyz"))
            .unwrap_err();
        assert_eq!(err.code, "INFRA_ERROR");
        assert_eq!(err.reason_code.as_deref(), Some("omp_binary_not_found"));
    }

    #[test]
    fn stderr_tail_buffer_multibyte_utf8_over_16kib_never_panics() {
        let mut buf = TailBuffer::new(STDERR_TAIL_MAX_BYTES);
        let cjk_line = "错误诊断信息：工具执行失败，正在重试🚀🔥\n";
        let repeats = (STDERR_TAIL_MAX_BYTES * 2 / cjk_line.len()) + 5;
        for _ in 0..repeats {
            buf.push_str(cjk_line);
        }
        let tail = buf.to_tail_string();
        assert!(tail.len() >= STDERR_TAIL_MAX_BYTES);
        assert!(tail.len() <= STDERR_TAIL_MAX_BYTES + 4);
        assert!(std::str::from_utf8(tail.as_bytes()).is_ok());
        assert!(tail.ends_with(cjk_line));
    }

    #[tokio::test]
    async fn spawn_stderr_tail_reader_handles_multibyte_utf8_stream_over_16kib() {
        let (mut writer, reader) = duplex(8192);
        let tail = spawn_stderr_tail_reader(reader);

        let chunk = "日本語テスト🎉マルチバイト出力ライン\n";
        let repeats = (STDERR_TAIL_MAX_BYTES / chunk.len()) + 20;
        for _ in 0..repeats {
            writer.write_all(chunk.as_bytes()).await.unwrap();
        }
        writer
            .write_all("FINAL_TAIL_MARKER✅\n".as_bytes())
            .await
            .unwrap();
        writer.shutdown().await.unwrap();
        drop(writer);

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if tail
                    .lock()
                    .await
                    .as_tail()
                    .ends_with("FINAL_TAIL_MARKER✅\n")
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("stderr tail reader did not finish");

        let captured = tail.lock().await.to_tail_string();
        assert!(captured.len() >= STDERR_TAIL_MAX_BYTES);
        assert!(captured.len() <= STDERR_TAIL_MAX_BYTES + 4);
        assert!(captured.ends_with("FINAL_TAIL_MARKER✅\n"));
    }

    #[tokio::test]
    async fn omp_handshake_prompt_ack_session_settled_and_eof_exit() {
        let (client_to_agent, agent_in) = duplex(64 * 1024);
        let (mut agent_out, agent_to_client) = duplex(64 * 1024);

        let mut stderr_buf = TailBuffer::new(STDERR_TAIL_MAX_BYTES);
        stderr_buf.push_str("omp diagnostic tail");
        let stderr_tail = Arc::new(Mutex::new(stderr_buf));
        let (exit_tx, exit_rx) = oneshot::channel::<i64>();
        let (close_tx, close_rx) = oneshot::channel::<()>();

        let agent_task = tokio::spawn(async move {
            let mut in_reader = BufReader::new(agent_in);

            // 1. Send ready frame
            write_json_line(&mut agent_out, &json!({ "type": "ready" })).await;

            // 2. Receive negotiate_protocol(2)
            let neg = read_json_line(&mut in_reader).await;
            assert_eq!(neg["type"], "negotiate_protocol");
            assert_eq!(neg["protocolVersion"], 2);
            let neg_id = neg["id"].as_str().unwrap().to_string();

            // Send an early frame before negotiate response to verify early buffering
            write_json_line(
                &mut agent_out,
                &json!({
                    "type": "message_update",
                    "assistantMessageEvent": { "type": "text_delta", "delta": "early-hello" }
                }),
            )
            .await;

            // Reply to negotiate_protocol
            write_json_line(
                &mut agent_out,
                &json!({
                    "type": "response",
                    "id": neg_id,
                    "success": true,
                    "data": { "protocolVersion": 2 }
                }),
            )
            .await;

            // 3. Receive prompt #1 and reply with agentInvoked: false
            let p1 = read_json_line(&mut in_reader).await;
            assert_eq!(p1["type"], "prompt");
            assert_eq!(p1["id"], "p1");
            write_json_line(
                &mut agent_out,
                &json!({
                    "type": "response",
                    "id": "p1",
                    "success": true,
                    "data": { "agentInvoked": false }
                }),
            )
            .await;

            // 4. Receive prompt #2, ack normally, emit prompt_result + session_settled
            let p2 = read_json_line(&mut in_reader).await;
            assert_eq!(p2["type"], "prompt");
            assert_eq!(p2["id"], "p2");
            write_json_line(
                &mut agent_out,
                &json!({
                    "type": "response",
                    "id": "p2",
                    "success": true,
                    "data": { "agentInvoked": true }
                }),
            )
            .await;
            write_json_line(
                &mut agent_out,
                &json!({
                    "type": "prompt_result",
                    "id": "p2",
                    "status": "completed",
                    "sessionSettled": false
                }),
            )
            .await;
            write_json_line(&mut agent_out, &json!({ "type": "session_settled" })).await;

            // 5. Expect get_state RPC triggered by session_settled
            let gs = read_json_line(&mut in_reader).await;
            assert_eq!(gs["type"], "get_state");
            let gs_id = gs["id"].as_str().unwrap().to_string();
            write_json_line(
                &mut agent_out,
                &json!({
                    "type": "response",
                    "id": gs_id,
                    "success": true,
                    "data": {
                        "isSettled": true,
                        "hasPendingAsyncWork": false,
                        "isStreaming": false,
                        "isCompacting": false,
                        "queuedMessageCount": 0
                    }
                }),
            )
            .await;

            // 6. Wait for test to observe TurnSettled, then close stdout to simulate EOF
            let _ = close_rx.await;
            drop(agent_out);
            let _ = exit_tx.send(42);
        });

        let mut handle = start_omp_on_streams(
            BufReader::new(agent_to_client),
            client_to_agent,
            stderr_tail,
            "omp-thread-1".into(),
            0,
            async move { exit_rx.await.unwrap_or(-1) },
        )
        .await
        .expect("OMP handshake should succeed");

        assert_eq!(handle.thread_id, "omp-thread-1");
        assert_eq!(handle.driver_kind, "omp-rpc");

        // Early frame delivered first
        match next_event(&mut handle.events).await {
            AgentEvent::TextDelta(t) => assert_eq!(t, "early-hello"),
            other => panic!("expected early TextDelta, got {:?}", other),
        }

        // Prompt #1 with agentInvoked: false immediately emits TurnSettled
        let ack1 = handle.prompt("p1", "/help").await.expect("prompt 1 ack");
        assert_eq!(ack1["data"]["agentInvoked"], false);
        match next_event(&mut handle.events).await {
            AgentEvent::TurnSettled {
                status,
                error,
                prompt_id,
            } => {
                assert_eq!(status, "completed");
                assert_eq!(error, None);
                assert_eq!(prompt_id.as_deref(), Some("p1"));
            }
            other => panic!("expected TurnSettled for p1, got {:?}", other),
        }

        // Prompt #2 settles after session_settled + get_state confirmation
        let ack2 = handle.prompt("p2", "do work").await.expect("prompt 2 ack");
        assert_eq!(ack2["data"]["agentInvoked"], true);
        match next_event(&mut handle.events).await {
            AgentEvent::TurnSettled {
                status,
                error,
                prompt_id,
            } => {
                assert_eq!(status, "completed");
                assert_eq!(error, None);
                assert_eq!(prompt_id, None);
            }
            other => panic!(
                "expected TurnSettled after session_settled, got {:?}",
                other
            ),
        }

        // EOF triggers wait_exit hook and emits Exited with code & stderr_tail
        let _ = close_tx.send(());
        match next_event(&mut handle.events).await {
            AgentEvent::Exited { code, stderr_tail } => {
                assert_eq!(code, 42);
                assert_eq!(stderr_tail, "omp diagnostic tail");
            }
            other => panic!("expected Exited event, got {:?}", other),
        }

        agent_task.await.unwrap();
    }

    #[tokio::test]
    async fn omp_handshake_rejects_unsupported_protocol_version() {
        let (client_to_agent, agent_in) = duplex(16 * 1024);
        let (mut agent_out, agent_to_client) = duplex(16 * 1024);

        let agent_task = tokio::spawn(async move {
            let mut in_reader = BufReader::new(agent_in);
            write_json_line(&mut agent_out, &json!({ "type": "ready" })).await;
            let neg = read_json_line(&mut in_reader).await;
            let neg_id = neg["id"].as_str().unwrap().to_string();
            write_json_line(
                &mut agent_out,
                &json!({
                    "type": "response",
                    "id": neg_id,
                    "success": true,
                    "data": { "protocolVersion": 1 }
                }),
            )
            .await;
        });

        let err = match start_omp_on_streams(
            BufReader::new(agent_to_client),
            client_to_agent,
            Arc::new(Mutex::new(TailBuffer::new(STDERR_TAIL_MAX_BYTES))),
            "omp-thread-bad".into(),
            0,
            async { 0 },
        )
        .await
        {
            Ok(_) => panic!("expected protocolVersion 1 to be rejected"),
            Err(e) => e,
        };
        assert_eq!(err.code, "UNSUPPORTED_CAPABILITY");
        assert_eq!(err.reason_code.as_deref(), Some("protocol_v2_rejected"));

        agent_task.await.unwrap();
    }

    #[tokio::test]
    async fn acp_initialize_session_load_fallback_updates_fs_permission_and_unknown_method() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let workspace_dir = tmp.path().join("workspace");
        let outside_dir = tmp.path().join("outside");
        std::fs::create_dir_all(&workspace_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let in_ws_file = workspace_dir.join("hello.txt");
        let out_ws_file = outside_dir.join("secret.txt");
        std::fs::write(&in_ws_file, "workspace file content").unwrap();
        std::fs::write(&out_ws_file, "outside secret").unwrap();

        let in_ws_path = in_ws_file.to_string_lossy().into_owned();
        let out_ws_path = out_ws_file.to_string_lossy().into_owned();

        let (client_to_agent, agent_in) = duplex(64 * 1024);
        let (mut agent_out, agent_to_client) = duplex(64 * 1024);
        let mut stderr_buf = TailBuffer::new(STDERR_TAIL_MAX_BYTES);
        stderr_buf.push_str("acp stderr");
        let stderr_tail = Arc::new(Mutex::new(stderr_buf));

        let agent_task = tokio::spawn(async move {
            let mut in_reader = BufReader::new(agent_in);

            // 1. initialize
            let init = read_json_line(&mut in_reader).await;
            assert_eq!(init["method"], "initialize");
            write_json_line(
                &mut agent_out,
                &json!({ "jsonrpc": "2.0", "id": init["id"], "result": { "protocolVersion": 1 } }),
            )
            .await;

            // 2. session/load -> respond with error to trigger fallback to session/new
            let load = read_json_line(&mut in_reader).await;
            assert_eq!(load["method"], "session/load");
            assert_eq!(load["params"]["sessionId"], "stale-session-id");
            write_json_line(
                &mut agent_out,
                &json!({
                    "jsonrpc": "2.0",
                    "id": load["id"],
                    "error": { "code": -32000, "message": "session not found" }
                }),
            )
            .await;

            // 3. session/new fallback
            let new_s = read_json_line(&mut in_reader).await;
            assert_eq!(new_s["method"], "session/new");
            write_json_line(
                &mut agent_out,
                &json!({
                    "jsonrpc": "2.0",
                    "id": new_s["id"],
                    "result": { "sessionId": "fresh-acp-sess-1" }
                }),
            )
            .await;

            // 4. Emit session/update events
            write_json_line(
                &mut agent_out,
                &json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": { "update": { "sessionUpdate": "agent_message_chunk", "content": { "text": "hello " } } }
                }),
            )
            .await;
            write_json_line(
                &mut agent_out,
                &json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": { "update": { "sessionUpdate": "agent_thought_chunk", "content": { "text": "pondering" } } }
                }),
            )
            .await;
            write_json_line(
                &mut agent_out,
                &json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": { "update": { "sessionUpdate": "tool_call", "toolCallId": "tc1", "title": "read_file", "rawInput": { "path": "a.rs" } } }
                }),
            )
            .await;
            write_json_line(
                &mut agent_out,
                &json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": { "update": { "sessionUpdate": "tool_call_update", "toolCallId": "tc1", "title": "read_file", "status": "completed", "content": "ok" } }
                }),
            )
            .await;
            write_json_line(
                &mut agent_out,
                &json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": { "update": { "sessionUpdate": "plan", "entries": [{ "content": "step 1", "status": "in_progress" }] } }
                }),
            )
            .await;

            // 5. fs/read_text_file inside workspace -> succeeds
            write_json_line(
                &mut agent_out,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 10,
                    "method": "fs/read_text_file",
                    "params": { "path": in_ws_path }
                }),
            )
            .await;
            let fs_ok = read_json_line(&mut in_reader).await;
            assert_eq!(fs_ok["id"], 10);
            assert_eq!(fs_ok["result"]["content"], "workspace file content");

            // 6. fs/read_text_file outside workspace -> -32001 error
            write_json_line(
                &mut agent_out,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 11,
                    "method": "fs/read_text_file",
                    "params": { "path": out_ws_path }
                }),
            )
            .await;
            let fs_err = read_json_line(&mut in_reader).await;
            assert_eq!(fs_err["id"], 11);
            assert_eq!(fs_err["error"]["code"], -32001);

            // 7. session/request_permission -> expect reply_acp back
            write_json_line(
                &mut agent_out,
                &json!({
                    "jsonrpc": "2.0",
                    "id": "perm-1",
                    "method": "session/request_permission",
                    "params": { "tool": "bash" }
                }),
            )
            .await;
            let perm_reply = read_json_line(&mut in_reader).await;
            assert_eq!(perm_reply["id"], "perm-1");
            assert_eq!(perm_reply["result"]["outcome"], "approved");

            // 8. Unknown method with id -> -32601 error
            write_json_line(
                &mut agent_out,
                &json!({
                    "jsonrpc": "2.0",
                    "id": 99,
                    "method": "custom/unsupported_method",
                    "params": {}
                }),
            )
            .await;
            let unk_err = read_json_line(&mut in_reader).await;
            assert_eq!(unk_err["id"], 99);
            assert_eq!(unk_err["error"]["code"], -32601);

            // 9. Receive session/prompt and settle turn
            let prompt_req = read_json_line(&mut in_reader).await;
            assert_eq!(prompt_req["method"], "session/prompt");
            write_json_line(
                &mut agent_out,
                &json!({
                    "jsonrpc": "2.0",
                    "id": prompt_req["id"],
                    "result": { "stopReason": "end_turn" }
                }),
            )
            .await;

            // 10. Close stream -> EOF
            drop(agent_out);
        });

        let mut handle = start_acp_on_streams(
            BufReader::new(agent_to_client),
            client_to_agent,
            stderr_tail,
            AcpStartConfig {
                cwd: workspace_dir.to_string_lossy().into_owned(),
                resume_thread_id: Some("stale-session-id".into()),
                driver_kind: "acp-v1".into(),
                model: None,
                thinking_level: None,
                pgid: 0,
                mcp_servers: Vec::new(),
            },
        )
        .await
        .expect("ACP initialize + fallback should succeed");

        assert_eq!(handle.thread_id, "fresh-acp-sess-1");
        assert_eq!(handle.driver_kind, "acp-v1");

        // Verify session/update events in order
        match next_event(&mut handle.events).await {
            AgentEvent::TextDelta(t) => assert_eq!(t, "hello "),
            other => panic!("expected TextDelta, got {:?}", other),
        }
        match next_event(&mut handle.events).await {
            AgentEvent::ThoughtDelta(t) => assert_eq!(t, "pondering"),
            other => panic!("expected ThoughtDelta, got {:?}", other),
        }
        match next_event(&mut handle.events).await {
            AgentEvent::ToolStart { id, name, args } => {
                assert_eq!(id, "tc1");
                assert_eq!(name, "read_file");
                assert_eq!(args["path"], "a.rs");
            }
            other => panic!("expected ToolStart, got {:?}", other),
        }
        match next_event(&mut handle.events).await {
            AgentEvent::ToolEnd {
                id,
                name,
                is_error,
                preview,
            } => {
                assert_eq!(id, "tc1");
                assert_eq!(name, "read_file");
                assert!(!is_error);
                assert_eq!(preview, "ok");
            }
            other => panic!("expected ToolEnd, got {:?}", other),
        }
        match next_event(&mut handle.events).await {
            AgentEvent::PlanUpdated { items } => {
                assert_eq!(items[0]["content"], "step 1");
            }
            other => panic!("expected PlanUpdated, got {:?}", other),
        }

        // Verify permission UiRequest and send reply_acp
        match next_event(&mut handle.events).await {
            AgentEvent::UiRequest { method, params, .. } => {
                assert_eq!(method, "acp_permission");
                assert_eq!(params["rawId"], "perm-1");
                assert_eq!(params["acp"]["tool"], "bash");
                handle.reply_acp(params["rawId"].clone(), json!({ "outcome": "approved" }));
            }
            other => panic!("expected UiRequest for permission, got {:?}", other),
        }

        // Verify steer returns Ok(false) on ACP v1
        assert!(!handle.steer("mid-turn steer").await.expect("steer result"));

        // Verify prompt accepted and settled
        let ack = handle
            .prompt("unused", "run task")
            .await
            .expect("prompt ack");
        assert_eq!(ack["accepted"], true);
        match next_event(&mut handle.events).await {
            AgentEvent::TurnSettled { status, error, .. } => {
                assert_eq!(status, "end_turn");
                assert_eq!(error, None);
            }
            other => panic!("expected TurnSettled, got {:?}", other),
        }

        // Verify EOF Exited event
        match next_event(&mut handle.events).await {
            AgentEvent::Exited { code, stderr_tail } => {
                assert_eq!(code, -1);
                assert_eq!(stderr_tail, "acp stderr");
            }
            other => panic!("expected Exited, got {:?}", other),
        }

        agent_task.await.unwrap();
    }

    #[test]
    fn build_omp_args_includes_model_and_thinking_only_when_set() {
        let mut spec = SpawnDriverSpec {
            driver_kind: "omp-rpc".into(),
            cwd: "/tmp/ws".into(),
            session_dir: "/tmp/sessions".into(),
            resume_thread_id: None,
            model: Some("anthropic/claude-opus-4-1".into()),
            thinking_level: Some("high".into()),
            autonomy_profile: "A2".into(),
            budget_usd: None,
            max_time: None,
            driver_command: None,
            env_extra: HashMap::new(),
            allow_custom_binary: true,
            server_default_omp: None,
            mcp_servers: Vec::new(),
        };
        let args = build_omp_args(
            &spec,
            Path::new("/tmp/overlay.yml"),
            "sess-1",
            false,
            Path::new("/tmp/sessions"),
        );
        let model_idx = args.iter().position(|a| a == "--model").expect("--model");
        assert_eq!(args[model_idx + 1], "anthropic/claude-opus-4-1");
        let thinking_idx = args
            .iter()
            .position(|a| a == "--thinking")
            .expect("--thinking");
        assert_eq!(args[thinking_idx + 1], "high");

        spec.model = None;
        spec.thinking_level = Some("default".into());
        let args_default = build_omp_args(
            &spec,
            Path::new("/tmp/overlay.yml"),
            "sess-1",
            false,
            Path::new("/tmp/sessions"),
        );
        assert!(!args_default.iter().any(|a| a == "--model"));
        assert!(!args_default.iter().any(|a| a == "--thinking"));
    }

    #[tokio::test]
    async fn start_acp_applies_dynamic_config_options_for_codex_and_omp_and_legacy_set_model_for_claude()
     {
        // 1. codex-acp shape: category=thought_level has id="reasoning_effort"
        {
            let (client_to_agent, agent_in) = duplex(16 * 1024);
            let (mut agent_out, agent_to_client) = duplex(16 * 1024);
            let stderr_tail = Arc::new(Mutex::new(TailBuffer::new(1024)));

            let agent_task = tokio::spawn(async move {
                let mut in_reader = BufReader::new(agent_in);
                let init_req = read_json_line(&mut in_reader).await;
                assert_eq!(init_req["method"], "initialize");
                write_json_line(
                    &mut agent_out,
                    &json!({ "jsonrpc": "2.0", "id": init_req["id"], "result": { "protocolVersion": 1 } }),
                )
                .await;

                let new_req = read_json_line(&mut in_reader).await;
                assert_eq!(new_req["method"], "session/new");
                write_json_line(
                    &mut agent_out,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": new_req["id"],
                        "result": {
                            "sessionId": "codex-sess-1",
                            "configOptions": [
                                { "category": "mode", "id": "mode", "type": "select", "currentValue": "auto" },
                                { "category": "model", "id": "model", "type": "select", "currentValue": "gpt-5.3-codex" },
                                { "category": "thought_level", "id": "reasoning_effort", "type": "select", "currentValue": "medium" }
                            ]
                        }
                    }),
                )
                .await;

                let set_model = read_json_line(&mut in_reader).await;
                assert_eq!(set_model["method"], "session/set_config_option");
                assert_eq!(set_model["params"]["sessionId"], "codex-sess-1");
                assert_eq!(set_model["params"]["configId"], "model");
                assert_eq!(set_model["params"]["value"], "o3");
                write_json_line(
                    &mut agent_out,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": set_model["id"],
                        "result": {
                            "configOptions": [
                                { "category": "model", "id": "model", "type": "select", "currentValue": "o3" },
                                { "category": "thought_level", "id": "reasoning_effort", "type": "select", "currentValue": "medium" }
                            ]
                        }
                    }),
                )
                .await;

                let set_think = read_json_line(&mut in_reader).await;
                assert_eq!(set_think["method"], "session/set_config_option");
                assert_eq!(set_think["params"]["sessionId"], "codex-sess-1");
                assert_eq!(set_think["params"]["configId"], "reasoning_effort");
                assert_eq!(set_think["params"]["value"], "high");
                write_json_line(
                    &mut agent_out,
                    &json!({ "jsonrpc": "2.0", "id": set_think["id"], "result": { "configOptions": [] } }),
                )
                .await;
                drop(agent_out);
            });

            let handle = start_acp_on_streams(
                BufReader::new(agent_to_client),
                client_to_agent,
                stderr_tail,
                AcpStartConfig {
                    cwd: "/tmp".into(),
                    resume_thread_id: None,
                    driver_kind: "codex-acp".into(),
                    model: Some("o3".into()),
                    thinking_level: Some("high".into()),
                    pgid: 0,
                    mcp_servers: Vec::new(),
                },
            )
            .await
            .expect("codex-acp startup should succeed");
            assert_eq!(handle.thread_id, "codex-sess-1");
            agent_task.await.unwrap();
        }

        // 2. omp-acp shape: category=thought_level has id="thinking"
        {
            let (client_to_agent, agent_in) = duplex(16 * 1024);
            let (mut agent_out, agent_to_client) = duplex(16 * 1024);
            let stderr_tail = Arc::new(Mutex::new(TailBuffer::new(1024)));

            let agent_task = tokio::spawn(async move {
                let mut in_reader = BufReader::new(agent_in);
                let init_req = read_json_line(&mut in_reader).await;
                write_json_line(
                    &mut agent_out,
                    &json!({ "jsonrpc": "2.0", "id": init_req["id"], "result": { "protocolVersion": 1 } }),
                )
                .await;

                let new_req = read_json_line(&mut in_reader).await;
                write_json_line(
                    &mut agent_out,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": new_req["id"],
                        "result": {
                            "sessionId": "omp-acp-sess-1",
                            "configOptions": [
                                { "category": "model", "id": "model", "type": "select", "currentValue": "demo/demo" },
                                { "category": "thought_level", "id": "thinking", "type": "select", "currentValue": "medium" }
                            ]
                        }
                    }),
                )
                .await;

                let set_think = read_json_line(&mut in_reader).await;
                assert_eq!(set_think["method"], "session/set_config_option");
                assert_eq!(set_think["params"]["configId"], "thinking");
                assert_eq!(set_think["params"]["value"], "low");
                write_json_line(
                    &mut agent_out,
                    &json!({ "jsonrpc": "2.0", "id": set_think["id"], "result": { "configOptions": [] } }),
                )
                .await;
                drop(agent_out);
            });

            let handle = start_acp_on_streams(
                BufReader::new(agent_to_client),
                client_to_agent,
                stderr_tail,
                AcpStartConfig {
                    cwd: "/tmp".into(),
                    resume_thread_id: None,
                    driver_kind: "acp:omp acp".into(),
                    model: None,
                    thinking_level: Some("low".into()),
                    pgid: 0,
                    mcp_servers: Vec::new(),
                },
            )
            .await
            .expect("omp-acp startup should succeed");
            assert_eq!(handle.thread_id, "omp-acp-sess-1");
            agent_task.await.unwrap();
        }

        // 3. claude-code-acp legacy shape: models without configOptions (and no thought_level)
        {
            let (client_to_agent, agent_in) = duplex(16 * 1024);
            let (mut agent_out, agent_to_client) = duplex(16 * 1024);
            let stderr_tail = Arc::new(Mutex::new(TailBuffer::new(1024)));

            let agent_task = tokio::spawn(async move {
                let mut in_reader = BufReader::new(agent_in);
                let init_req = read_json_line(&mut in_reader).await;
                write_json_line(
                    &mut agent_out,
                    &json!({ "jsonrpc": "2.0", "id": init_req["id"], "result": { "protocolVersion": 1 } }),
                )
                .await;

                let new_req = read_json_line(&mut in_reader).await;
                write_json_line(
                    &mut agent_out,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": new_req["id"],
                        "result": {
                            "sessionId": "claude-sess-1",
                            "models": {
                                "currentModelId": "default",
                                "availableModels": [
                                    { "modelId": "default", "name": "Default" },
                                    { "modelId": "opus", "name": "Opus" }
                                ]
                            }
                        }
                    }),
                )
                .await;

                let set_model = read_json_line(&mut in_reader).await;
                assert_eq!(set_model["method"], "session/set_model");
                assert_eq!(set_model["params"]["sessionId"], "claude-sess-1");
                assert_eq!(set_model["params"]["modelId"], "opus");
                write_json_line(
                    &mut agent_out,
                    &json!({ "jsonrpc": "2.0", "id": set_model["id"], "result": {} }),
                )
                .await;
                drop(agent_out);
            });

            let handle = start_acp_on_streams(
                BufReader::new(agent_to_client),
                client_to_agent,
                stderr_tail,
                AcpStartConfig {
                    cwd: "/tmp".into(),
                    resume_thread_id: None,
                    driver_kind: "claude-code-acp".into(),
                    model: Some("opus".into()),
                    thinking_level: Some("high".into()),
                    pgid: 0,
                    mcp_servers: Vec::new(),
                },
            )
            .await
            .expect("claude-code-acp startup should succeed even without thinking option");
            assert_eq!(handle.thread_id, "claude-sess-1");
            agent_task.await.unwrap();
        }
    }

    #[test]
    fn acp_tool_preview_extracts_content_blocks_diff_raw_output_and_caps_at_4000_chars() {
        // 1. Nested ACP content blocks (text + diff)
        let upd_blocks = json!({
            "content": [
                { "type": "content", "content": { "type": "text", "text": "Read 42 lines" } },
                { "type": "diff", "path": "src/lib.rs", "oldText": "a", "newText": "pub fn ok() {}" }
            ],
            "rawOutput": { "formatted_output": "should not override content" }
        });
        let p = extract_acp_tool_preview(&upd_blocks);
        assert!(p.contains("Read 42 lines"));
        assert!(p.contains("diff: src/lib.rs"));
        assert!(p.contains("pub fn ok() {}"));
        assert!(!p.contains("should not override content"));

        // 2. Fallback to Codex-style rawOutput.formatted_output when content is empty/missing
        let upd_codex = json!({
            "content": [],
            "rawOutput": {
                "process_id": "p1",
                "formatted_output": "test result: ok. 12 passed; 0 failed"
            }
        });
        assert_eq!(
            extract_acp_tool_preview(&upd_codex),
            "test result: ok. 12 passed; 0 failed"
        );

        // 3. Fallback to rawOutput stdout + stderr
        let upd_stdio = json!({
            "rawOutput": { "stdout": "line1", "stderr": "warn1" }
        });
        assert_eq!(extract_acp_tool_preview(&upd_stdio), "line1\nwarn1");

        // 4. 4,000-character preview cap (with trailing ellipsis)
        let long_text = "x".repeat(4500);
        let upd_long = json!({
            "content": [{ "type": "text", "text": long_text }]
        });
        let capped = extract_acp_tool_preview(&upd_long);
        assert_eq!(capped.chars().count(), 4001);
        assert!(capped.ends_with('…'));
    }
}
