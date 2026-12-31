use crate::types::{RpcError, RpcResult, new_id, now_ms};
use base64::Engine;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, mpsc, oneshot};

#[derive(Debug, Clone)]
pub enum AgentEvent {
    TextDelta(String),
    ThoughtDelta(String),
    AssistantMessage {
        text: String,
        tokens: i64,
        cost_usd: f64,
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
    Exited {
        code: i64,
        stderr_tail: String,
    },
}

pub enum DriverCmd {
    Prompt {
        id: String,
        text: String,
        reply: oneshot::Sender<RpcResult<Value>>,
    },
    Steer {
        text: String,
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
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(DriverCmd::Prompt {
                id: id.to_string(),
                text: text.to_string(),
                reply: tx,
            })
            .map_err(|_| RpcError::new("DRIVER_EXITED", "agent driver is closed"))?;
        tokio::time::timeout(std::time::Duration::from_secs(60), rx)
            .await
            .map_err(|_| RpcError::new("TIMEOUT", "prompt rpc ack timed out"))?
            .map_err(|_| RpcError::new("DRIVER_EXITED", "prompt reply dropped"))?
    }

    pub async fn steer(&self, text: &str) -> RpcResult<bool> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(DriverCmd::Steer {
                text: text.to_string(),
                reply: tx,
            })
            .map_err(|_| RpcError::new("DRIVER_EXITED", "agent driver is closed"))?;
        tokio::time::timeout(std::time::Duration::from_secs(10), rx)
            .await
            .map_err(|_| RpcError::new("TIMEOUT", "steer rpc timed out"))?
            .map_err(|_| RpcError::new("DRIVER_EXITED", "steer reply dropped"))?
    }

    pub async fn interrupt(&self) -> RpcResult<()> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(DriverCmd::Interrupt { reply: tx })
            .map_err(|_| RpcError::new("DRIVER_EXITED", "agent driver is closed"))?;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(8), rx).await;
        Ok(())
    }

    pub fn reply_ui(&self, id: &str, payload: Value) {
        let _ = self.tx.send(DriverCmd::ReplyUi {
            id: id.to_string(),
            payload,
        });
    }

    pub fn reply_acp(&self, id: Value, result: Value) {
        let _ = self.tx.send(DriverCmd::ReplyAcp { id, result });
    }

    pub fn reply_acp_error(&self, id: Value, code: i64, message: &str) {
        let _ = self.tx.send(DriverCmd::ReplyAcpError {
            id,
            code,
            message: message.to_string(),
        });
    }

    pub fn ui_responder(&self) -> UiResponder {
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
    pub fn reply_ui(&self, id: &str, payload: Value) {
        let _ = self.tx.send(DriverCmd::ReplyUi {
            id: id.to_string(),
            payload,
        });
    }

    pub fn reply_acp(&self, id: Value, result: Value) {
        let _ = self.tx.send(DriverCmd::ReplyAcp { id, result });
    }

    pub fn reply_acp_error(&self, id: Value, code: i64, message: &str) {
        let _ = self.tx.send(DriverCmd::ReplyAcpError {
            id,
            code,
            message: message.to_string(),
        });
    }
}

pub const ALLOWED_ACP_BINARIES: &[&str] =
    &["claude-code-acp", "codex-acp", "gemini-acp", "omp-acp"];

pub fn is_allowlisted_driver_kind(kind: &str) -> bool {
    matches!(kind, "omp-rpc" | "acp-v1" | "acp")
}

pub fn validate_driver_binary(
    driver_kind: &str,
    command: Option<&str>,
    server_default_omp: Option<&str>,
    allow_custom_binary: bool,
) -> RpcResult<()> {
    if let Some(raw) = command {
        if raw.contains('\0') {
            return Err(RpcError::forbidden("driver command contains null byte")
                .with_reason("driver_binary_not_allowed"));
        }
        if raw.trim().is_empty() {
            return Err(RpcError::invalid("empty driver command"));
        }
    }
    if allow_custom_binary {
        return Ok(());
    }
    let is_acp = driver_kind.starts_with("acp");
    if !is_acp {
        if driver_kind != "omp-rpc" {
            return Err(RpcError::forbidden(format!(
                "driverKind '{}' is not in server allowlist",
                driver_kind
            ))
            .with_reason("driver_kind_not_allowed"));
        }
        if let Some(cmd) = command.map(str::trim).filter(|s| !s.is_empty()) {
            let matches_server_default = server_default_omp
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|def| def == cmd)
                .unwrap_or(false);
            if !matches_server_default && cmd != "omp" {
                return Err(RpcError::forbidden(format!(
                    "driver binary '{}' is not allowed for non-local sessions (requires auth.full)",
                    cmd
                ))
                .with_reason("driver_binary_not_allowed"));
            }
        }
        return Ok(());
    }

    if !is_allowlisted_driver_kind(driver_kind) {
        return Err(RpcError::forbidden(format!(
            "ACP driverKind '{}' is not in server allowlist (requires auth.full)",
            driver_kind
        ))
        .with_reason("driver_kind_not_allowed"));
    }

    if let Some(raw) = command.map(str::trim).filter(|s| !s.is_empty()) {
        let parts: Vec<&str> = raw.split_whitespace().collect();
        if parts.len() != 1 {
            return Err(RpcError::forbidden(
                "custom ACP driver arguments are not allowed for non-local sessions (requires auth.full)",
            )
            .with_reason("driver_binary_not_allowed"));
        }
        let prog = parts[0];
        let env_extra_allowed: Vec<String> = std::env::var("WORKSTATION_ALLOWED_ACP_BINS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let allowed_exact = env_extra_allowed.iter().any(|a| a == prog);
        let allowed_builtin =
            !prog.contains('/') && !prog.contains('\\') && ALLOWED_ACP_BINARIES.contains(&prog);
        if !allowed_builtin && !allowed_exact {
            return Err(RpcError::forbidden(format!(
                "ACP driver binary '{}' is not in server allowlist (requires auth.full)",
                prog
            ))
            .with_reason("driver_binary_not_allowed"));
        }
    }
    Ok(())
}

pub struct SpawnDriverSpec {
    pub driver_kind: String,
    pub cwd: String,
    pub session_dir: String,
    pub resume_thread_id: Option<String>,
    pub model: Option<String>,
    pub autonomy_profile: String,
    pub budget_usd: Option<f64>,
    pub max_time: Option<String>,
    pub driver_command: Option<String>,
    pub env_extra: HashMap<String, String>,
    pub allow_custom_binary: bool,
    pub server_default_omp: Option<String>,
}

fn sanitize_env(extra: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (k, v) in std::env::vars() {
        if k.starts_with("PI_") || k.starts_with("OMP_") {
            continue;
        }
        out.push((k, v));
    }
    out.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
    out.push(("GIT_PAGER".into(), "cat".into()));
    for (k, v) in extra {
        out.push((k.clone(), v.clone()));
    }
    out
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

pub fn resolve_omp_bin(explicit: Option<&str>) -> RpcResult<String> {
    if let Some(p) = explicit.filter(|s| !s.is_empty()) {
        if Path::new(p).is_file() {
            return Ok(p.to_string());
        }
        if !p.contains('/')
            && let Ok(path_env) = std::env::var("PATH")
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
    if let Ok(home) = std::env::var("HOME") {
        let tern = format!("{}/Library/Application Support/Tern/omp/bin/omp", home);
        if Path::new(&tern).is_file() {
            return Ok(tern);
        }
    }
    if let Ok(path_env) = std::env::var("PATH") {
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

pub fn write_overlay_yaml(home: &Path, tag: &str, _autonomy: &str) -> RpcResult<PathBuf> {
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

type PendingMap = Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>;
type StdinShared = Arc<tokio::sync::Mutex<tokio::process::ChildStdin>>;

async fn write_line_stdin(stdin: &StdinShared, v: &Value) -> RpcResult<()> {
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

async fn call_rpc(
    stdin: &StdinShared,
    pending: &PendingMap,
    mut frame: Value,
    timeout_ms: u64,
) -> RpcResult<Value> {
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

fn extract_assistant_text(msg: &Value) -> (String, i64) {
    let mut out = String::new();
    match msg.get("content") {
        Some(Value::String(s)) => out.push_str(s),
        Some(Value::Array(arr)) => {
            for b in arr {
                if b.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(t) = b.get("text").and_then(Value::as_str)
                {
                    out.push_str(t);
                }
            }
        }
        _ => {}
    }
    let usage = msg.get("usage").or_else(|| msg.get("usageTokens"));
    let tokens = usage
        .and_then(|u| u.get("totalTokens").or_else(|| u.get("total_tokens")))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    (out, tokens)
}

pub async fn spawn_driver(spec: &SpawnDriverSpec, home: &Path) -> RpcResult<DriverHandle> {
    if spec.driver_kind == "omp-rpc" {
        spawn_omp(spec, home).await
    } else {
        spawn_acp(spec).await
    }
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
            args.push(session_id.clone());
        }
    } else {
        args.push("--session-id".into());
        args.push(session_id.clone());
    }
    if !session_dir.as_os_str().is_empty() {
        args.push("--session-dir".into());
        args.push(session_dir.to_string_lossy().into_owned());
    }
    if let Some(m) = &spec.model {
        args.push("--model".into());
        args.push(m.clone());
    }
    if let Some(b) = spec.budget_usd.filter(|v| *v > 0.0) {
        args.push("--max-cost".into());
        args.push(b.to_string());
    }
    if let Some(mt) = &spec.max_time {
        args.push("--max-time".into());
        args.push(mt.clone());
    }

    let mut child = make_command(&omp_bin, &args, &cwd, &spec.env_extra)
        .spawn()
        .map_err(|e| {
            RpcError::new("INFRA_ERROR", format!("failed to spawn omp: {}", e))
                .with_reason("omp_spawn_failed")
        })?;
    let pgid = child.id().unwrap_or(0) as i32;
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let stdin_shared: StdinShared = Arc::new(tokio::sync::Mutex::new(stdin));
    let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));

    // stderr tail ring for crash diagnostics
    let stderr_tail = Arc::new(Mutex::new(String::new()));
    {
        let st = stderr_tail.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(&mut stderr);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let mut s = st.lock().await;
                        s.push_str(&line);
                        if s.len() > 16 * 1024 {
                            let keep = s.len() - 16 * 1024;
                            s.drain(..keep);
                        }
                    }
                }
            }
        });
    }

    // Await ready frame with timeout before negotiate
    let mut reader = BufReader::new(stdout);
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
            let _ = child.kill().await;
            return Err(
                RpcError::new("INFRA_ERROR", format!("omp exited before ready: {}", e))
                    .with_reason("omp_handshake_eof"),
            );
        }
        Err(_) => {
            let _ = child.kill().await;
            return Err(
                RpcError::new("TIMEOUT", "omp ready handshake timed out after 30s")
                    .with_reason("omp_ready_timeout"),
            );
        }
    }

    // negotiate_protocol(2)
    {
        let id = new_id("neg");
        let frame = json!({ "type": "negotiate_protocol", "protocolVersion": 2, "id": id });
        write_line_stdin(&stdin_shared, &frame).await?;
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
            Ok(Ok(true)) => {
                start_omp_tasks(
                    reader,
                    child,
                    stdin_shared,
                    pending,
                    stderr_tail,
                    early,
                    session_id.clone(),
                    pgid,
                )
                .await
            }
            Ok(Ok(false)) => {
                let _ = child.kill().await;
                Err(
                    RpcError::new("UNSUPPORTED_CAPABILITY", "omp rejected protocolVersion 2")
                        .with_reason("protocol_v2_rejected"),
                )
            }
            Ok(Err(e)) => {
                let _ = child.kill().await;
                Err(RpcError::new(
                    "INFRA_ERROR",
                    format!("omp negotiate read error: {}", e),
                ))
            }
            Err(_) => {
                let _ = child.kill().await;
                Err(RpcError::new("TIMEOUT", "omp negotiate_protocol timed out"))
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn start_omp_tasks(
    mut reader: tokio::io::BufReader<tokio::process::ChildStdout>,
    mut child: Child,
    stdin_shared: StdinShared,
    pending: PendingMap,
    stderr_tail: Arc<Mutex<String>>,
    early: Vec<Value>,
    thread_id: String,
    pgid: i32,
) -> RpcResult<DriverHandle> {
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<DriverCmd>();
    let (ev_tx, ev_rx) = mpsc::unbounded_channel::<AgentEvent>();

    let pending_w = pending.clone();
    let stdin_w = stdin_shared.clone();
    let turn_epoch = Arc::new(AtomicU64::new(0));
    let turn_epoch_w = turn_epoch.clone();
    let closing = Arc::new(AtomicBool::new(false));
    let closing_w = closing.clone();
    let closing_h = closing.clone();

    // Writer loop
    let ev_tx_w = ev_tx.clone();
    tokio::spawn(async move {
        while let Some(cmd) = cmd_rx.recv().await {
            match cmd {
                DriverCmd::Prompt { id, text, reply } => {
                    turn_epoch_w.fetch_add(1, Ordering::SeqCst);
                    let f = json!({ "type": "prompt", "id": id, "message": text });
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
                DriverCmd::Steer { text, reply } => {
                    let f = json!({ "type": "steer", "message": text });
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
                        preview: crate::types::truncate_chars(&res_str, 500),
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
                    turn_epoch.fetch_add(1, Ordering::SeqCst);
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
                        let pid = f.get("id").and_then(Value::as_str).map(|s| s.to_string());
                        let _ = ev_tx.send(AgentEvent::TurnSettled {
                            status: st,
                            error: err,
                            prompt_id: pid,
                        });
                    }
                }
                "session_settled"
                    if !closing.load(Ordering::SeqCst)
                        && settle_check_in_flight
                            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok() =>
                {
                    let stdin_c = stdin_shared.clone();
                    let pending_c = pending.clone();
                    let ev_tx_c = ev_tx.clone();
                    let outcome_c = last_prompt_outcome.clone();
                    let flag_c = settle_check_in_flight.clone();
                    let epoch_c = turn_epoch.clone();
                    let closing_c = closing.clone();
                    let expected_epoch = turn_epoch.load(Ordering::SeqCst);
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
                        {
                            let (st, err) = outcome_c.lock().await.clone();
                            let _ = ev_tx_c.send(AgentEvent::TurnSettled {
                                status: st,
                                error: err,
                                prompt_id: None,
                            });
                        }
                    });
                }
                _ => {}
            }
        }
        // Child exited or stdout EOF
        turn_epoch.fetch_add(1, Ordering::SeqCst);
        let code = match tokio::time::timeout(std::time::Duration::from_secs(3), child.wait()).await
        {
            Ok(Ok(st)) => st.code().unwrap_or(-1) as i64,
            _ => {
                let _ = child.kill().await;
                -1
            }
        };
        let tail = stderr_tail.lock().await.clone();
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
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut stderr = child.stderr.take().unwrap();
    let stdin_shared: StdinShared = Arc::new(tokio::sync::Mutex::new(stdin));
    let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));

    let stderr_tail = Arc::new(Mutex::new(String::new()));
    {
        let st = stderr_tail.clone();
        tokio::spawn(async move {
            let mut r = BufReader::new(&mut stderr);
            let mut l = String::new();
            loop {
                l.clear();
                match r.read_line(&mut l).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let mut s = st.lock().await;
                        s.push_str(&l);
                        if s.len() > 16 * 1024 {
                            let k = s.len() - 16 * 1024;
                            s.drain(..k);
                        }
                    }
                }
            }
        });
    }

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<DriverCmd>();
    let (ev_tx, ev_rx) = mpsc::unbounded_channel::<AgentEvent>();
    let active_prompt: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));

    // Reader
    let cwd_for_fs = spec.cwd.clone();
    let pending_r = pending.clone();
    let stdin_for_r = stdin_shared.clone();
    let stderr_for_r = stderr_tail.clone();
    let active_prompt_r = active_prompt.clone();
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
                                    preview: upd
                                        .get("content")
                                        .map(|v| v.to_string())
                                        .unwrap_or_default(),
                                });
                            }
                        }
                        "plan" => {
                            let _ = ev_tx.send(AgentEvent::PlanUpdated {
                                items: upd.get("entries").cloned().unwrap_or(Value::Null),
                            });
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
        let tail = stderr_for_r.lock().await.clone();
        let _ = ev_tx.send(AgentEvent::Exited {
            code: -1,
            stderr_tail: tail,
        });
    });

    let thread_id_res: RpcResult<String> = async {
        let init = json!({ "jsonrpc": "2.0", "method": "initialize", "params": {
            "protocolVersion": 1,
            "clientCapabilities": { "fs": { "readTextFile": true, "writeTextFile": true }, "terminal": false }
        } });
        let init_r = call_rpc(&stdin_shared, &pending, init, 30_000).await?;
        if let Some(err) = init_r.get("error") {
            return Err(RpcError::new("INFRA_ERROR", format!("ACP initialize failed: {}", err)));
        }

        if let Some(sid) = spec.resume_thread_id.clone().filter(|s| !s.is_empty()) {
            let load = json!({ "jsonrpc": "2.0", "method": "session/load", "params": { "sessionId": sid, "cwd": spec.cwd, "mcpServers": [] } });
            match call_rpc(&stdin_shared, &pending, load, 30_000).await {
                Ok(_) => Ok(sid),
                Err(_) => {
                    let new_s = json!({ "jsonrpc": "2.0", "method": "session/new", "params": { "cwd": spec.cwd, "mcpServers": [] } });
                    let r = call_rpc(&stdin_shared, &pending, new_s, 30_000).await?;
                    Ok(r.get("result").and_then(|r| r.get("sessionId")).and_then(Value::as_str).unwrap_or(&new_id("acp_sess")).to_string())
                }
            }
        } else {
            let new_s = json!({ "jsonrpc": "2.0", "method": "session/new", "params": { "cwd": spec.cwd, "mcpServers": [] } });
            let r = call_rpc(&stdin_shared, &pending, new_s, 30_000).await?;
            Ok(r.get("result").and_then(|r| r.get("sessionId")).and_then(Value::as_str).unwrap_or(&new_id("acp_sess")).to_string())
        }
    }.await;

    let thread_id = match thread_id_res {
        Ok(tid) => tid,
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

    // Writer + prompt forwarder
    {
        let stdin_w = stdin_shared.clone();
        let session_id = thread_id.clone();
        let active_p = active_prompt.clone();
        tokio::spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    DriverCmd::Prompt { text, reply, .. } => {
                        let rid = Value::String(new_id("acp_p"));
                        let mut f_c = json!({ "jsonrpc": "2.0", "method": "session/prompt", "params": { "sessionId": session_id, "prompt": [{ "type": "text", "text": text }] } });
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
                    DriverCmd::Steer { text: _, reply } => {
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
        driver_kind: spec.driver_kind.clone(),
        closing: Arc::new(AtomicBool::new(false)),
    })
}

pub fn has_sensitive_dir_component(p: &std::path::Path) -> bool {
    p.components().any(|c| {
        if let std::path::Component::Normal(os) = c {
            let s = os.to_string_lossy();
            matches!(
                s.as_ref(),
                ".git" | ".ssh" | ".gnupg" | ".aws" | ".kube" | ".docker"
            )
        } else {
            false
        }
    })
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
