use super::*;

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

pub(super) const OMP_SESSION_STATS_TIMEOUT_MS: u64 = 400;

#[derive(Debug, Default)]
pub(super) struct OmpStatsBaseline {
    input_tokens: i64,
    output_tokens: i64,
    reasoning_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    total_tokens: i64,
    cost_usd: f64,
}

pub(super) fn json_i64_field(obj: &Value, keys: &[&str]) -> i64 {
    for k in keys {
        if let Some(v) = obj.get(*k).and_then(Value::as_i64) {
            return v.max(0);
        }
    }
    0
}

pub(super) fn parse_omp_session_stats(
    resp: &Value,
    baseline: &mut OmpStatsBaseline,
) -> Option<AgentEvent> {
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

pub(super) async fn query_omp_session_stats<W: AsyncWrite + Unpin + Send + 'static>(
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

pub(super) async fn spawn_omp(spec: &SpawnDriverSpec, home: &Path) -> RpcResult<DriverHandle> {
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

pub(super) async fn omp_handshake<R, W>(
    reader: &mut R,
    stdin_shared: &StdinShared<W>,
) -> RpcResult<Vec<Value>>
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
pub(super) async fn start_omp_on_streams<R, W, F>(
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
pub(super) async fn start_omp_tasks<R, W, F>(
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

pub(super) fn build_omp_images_array(attachments: &[ResolvedAttachment]) -> Vec<Value> {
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
