use crate::rpc_pipe::RpcPipe;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, Mutex};

/// Pure Rust ACP v1 stdio server for Tern native chat (`tern acp workstation-omp`).
pub async fn run_acp_stdio(
    socket_path: PathBuf,
    default_cwd: String,
    driver_kind: String,
) -> anyhow::Result<()> {
    let rpc = Arc::new(
        RpcPipe::connect(&socket_path)
            .await
            .map_err(|e| anyhow::anyhow!("{}", e))?,
    );

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(line) = out_rx.recv().await {
            let mut b = line.into_bytes();
            b.push(b'\n');
            if stdout.write_all(&b).await.is_err() || stdout.flush().await.is_err() {
                break;
            }
        }
    });

    let sessions: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));

    let mut stdin_reader = BufReader::new(tokio::io::stdin());
    loop {
        let mut line = String::new();
        let n = stdin_reader.read_line(&mut line).await?;
        if n == 0 {
            break;
        }
        let Ok(req): serde_json::Result<Value> = serde_json::from_str(&line) else {
            continue;
        };
        let method = req
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if method.is_empty() {
            continue;
        }
        let id = req.get("id").cloned();
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
        let rpc_c = rpc.clone();
        let out_c = out_tx.clone();
        let sess_c = sessions.clone();
        let cwd_default = default_cwd.clone();
        let drv = driver_kind.clone();
        let socket_path_c = socket_path.clone();
        tokio::spawn(async move {
            match method.as_str() {
                "initialize" => {
                    if let Some(idv) = id {
                        send_json(
                            &out_c,
                            json!({ "jsonrpc": "2.0", "id": idv, "result": {
                            "protocolVersion": 1,
                            "agentCapabilities": {
                                "loadSession": true,
                                "promptCapabilities": { "image": false, "audio": false, "embeddedContext": false },
                                "mcpCapabilities": { "http": false, "sse": false }
                            },
                            "agentInfo": { "name": "workstation-omp", "title": "Workstation omp (Rust Server)", "version": "1.0.0" }
                        } }),
                        );
                    }
                }
                "authenticate" => {
                    if let Some(idv) = id {
                        send_json(&out_c, json!({ "jsonrpc": "2.0", "id": idv, "result": {} }));
                    }
                }
                "session/new" => {
                    let cwd = params
                        .get("cwd")
                        .and_then(Value::as_str)
                        .unwrap_or(&cwd_default)
                        .to_string();
                    let res = rpc_c.request("workstation.launch", json!({
                        "goal": format!("Tern native chat session ({})", cwd), "title": "Tern 原生会话 (workstation-omp)",
                        "mode": "session", "autoStart": false, "cwd": cwd, "driverKind": "omp-rpc",
                        "driverCommand": Value::Null
                    }), 15_000).await;
                    let _ = drv;
                    match res {
                        Ok(v) => {
                            if let Some(tid) = v.get("taskId").and_then(Value::as_str) {
                                let acp_sid = tid.to_string();
                                sess_c.lock().await.insert(acp_sid.clone(), tid.to_string());
                                if let Some(idv) = id {
                                    send_json(
                                        &out_c,
                                        json!({ "jsonrpc": "2.0", "id": idv, "result": { "sessionId": acp_sid } }),
                                    );
                                }
                            } else if let Some(idv) = id {
                                send_rpc_err(&out_c, idv, -32603, "launch returned no taskId");
                            }
                        }
                        Err(e) => {
                            if let Some(idv) = id {
                                send_rpc_err(&out_c, idv, -32603, &e.message);
                            }
                        }
                    }
                }
                "session/load" | "session/resume" => {
                    let sid = params
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let tid = if let Ok(t) = rpc_c
                        .request("task.get", json!({ "taskId": sid }), 10_000)
                        .await
                    {
                        t.get("task")
                            .and_then(|t| t.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or(&sid)
                            .to_string()
                    } else {
                        sid.clone()
                    };
                    sess_c.lock().await.insert(sid.clone(), tid.clone());

                    let ev_res = rpc_c
                        .request(
                            "context.events",
                            json!({ "taskId": tid, "limit": 300 }),
                            10_000,
                        )
                        .await;
                    if let Ok(v) = ev_res {
                        if let Some(evs) = v.get("events").and_then(Value::as_array) {
                            for e in evs {
                                let kind = e.get("type").and_then(Value::as_str).unwrap_or("");
                                let payload = e.get("payload").cloned().unwrap_or(Value::Null);
                                if kind == "agent_message" {
                                    if let Some(txt) = payload.get("text").and_then(Value::as_str) {
                                        send_update(&out_c, &sid, "agent_message_chunk", txt);
                                    }
                                } else if kind == "prompt_submitted" {
                                    if let Some(txt) = payload.get("text").and_then(Value::as_str) {
                                        send_json(
                                            &out_c,
                                            json!({ "jsonrpc": "2.0", "method": "session/update", "params": {
                                            "sessionId": sid, "update": { "sessionUpdate": "user_message_chunk", "content": { "type": "text", "text": txt } }
                                        } }),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    if let Some(idv) = id {
                        send_json(
                            &out_c,
                            json!({ "jsonrpc": "2.0", "id": idv, "result": { "sessionId": sid } }),
                        );
                    }
                }
                "session/prompt" => {
                    let sid = params
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let tid_opt = { sess_c.lock().await.get(&sid).cloned() };
                    let Some(tid) = tid_opt else {
                        if let Some(idv) = id {
                            send_rpc_err(&out_c, idv, -32602, "unknown sessionId");
                        }
                        return;
                    };
                    let text: String = params
                        .get("prompt")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|b| b.get("text").and_then(Value::as_str))
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .unwrap_or_default();

                    // Open dedicated UDS watch connection BEFORE submitting prompt so no settle event is missed.
                    let (watch_ready_tx, watch_ready_rx) = tokio::sync::oneshot::channel();
                    {
                        let out_w = out_c.clone();
                        let acp_sid_w = acp_sid_clone(&sid);
                        let tid_w = tid.clone();
                        let req_id_w = id.clone();
                        let sock_path_c = socket_path_c.clone();
                        tokio::spawn(async move {
                            watch_prompt_stream(
                                tid_w,
                                acp_sid_w,
                                req_id_w,
                                out_w,
                                watch_ready_tx,
                                &sock_path_c,
                            )
                            .await;
                        });
                    }
                    let _ = watch_ready_rx.await;

                    let sub_res = rpc_c
                        .request(
                            "prompt.submit",
                            json!({ "taskId": tid, "text": text, "mode": "auto" }),
                            15_000,
                        )
                        .await;
                    if let Err(e) = sub_res {
                        if let Some(idv) = id {
                            send_rpc_err(&out_c, idv, -32603, &e.message);
                        }
                    }
                }
                "session/cancel" => {
                    let sid = params
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let tid = { sess_c.lock().await.get(sid).cloned() };
                    if let Some(t) = tid {
                        let _ = rpc_c
                            .request("turn.interrupt", json!({ "taskId": t }), 5000)
                            .await;
                    }
                }
                _ => {
                    if let Some(idv) = id {
                        send_rpc_err(
                            &out_c,
                            idv,
                            -32601,
                            &format!("method not found: {}", method),
                        );
                    }
                }
            }
        });
    }
    Ok(())
}

fn acp_sid_clone(s: &str) -> String {
    s.to_string()
}

async fn watch_prompt_stream(
    tid: String,
    acp_sid: String,
    req_id: Option<Value>,
    out: mpsc::UnboundedSender<String>,
    ready: tokio::sync::oneshot::Sender<()>,
    sock_hint: &std::path::Path,
) {
    let sock = sock_hint.to_path_buf();
    let stream = match tokio::net::UnixStream::connect(&sock).await {
        Ok(s) => s,
        Err(_) => {
            let _ = ready.send(());
            if let Some(idv) = req_id {
                send_rpc_err(&out, idv, -32603, "watch socket unavailable");
            }
            return;
        }
    };
    let pipe = RpcPipe::from_stream_with_path(stream, sock.clone());
    let ch = format!("w_{}", uuid::Uuid::new_v4().simple());
    let ch_s = format!("s_{}", uuid::Uuid::new_v4().simple());
    pipe.subscribe_events(&ch, Some(&tid), 0).await.ok();
    let _ = pipe
        .request(
            "overview.subscribe",
            json!({ "channel": ch_s, "topic": format!("task_stream:{}", tid) }),
            5000,
        )
        .await
        .ok();

    // Drain initial catch-up pushes emitted during subscribe_events (seq baseline = max seq seen)
    let mut baseline_seq = 0i64;
    if let Ok(h) = pipe
        .request(
            "context.events",
            json!({ "taskId": tid, "limit": 500 }),
            10_000,
        )
        .await
    {
        if let Some(arr) = h.get("events").and_then(Value::as_array) {
            for e in arr {
                if let Some(s) = e.get("seq").and_then(Value::as_i64) {
                    if s > baseline_seq {
                        baseline_seq = s;
                    }
                }
            }
        }
    }
    let _ = pipe
        .request("bridge.unsubscribe", json!({ "subscriptionId": ch }), 5000)
        .await
        .ok();
    // Small drain of already queued push notifications before clean re-subscribe
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(20), pipe.next_push()).await
    {
    }
    pipe.subscribe_events(&ch, Some(&tid), baseline_seq)
        .await
        .ok();
    let _ = ready.send(());

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30 * 60);
    let mut streamed_live = false;
    loop {
        let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remain.is_zero() {
            if let Some(idv) = req_id {
                send_json(
                    &out,
                    json!({ "jsonrpc": "2.0", "id": idv, "result": { "stopReason": "max_tokens" } }),
                );
            }
            return;
        }
        match tokio::time::timeout(Duration::from_secs(60), pipe.next_push()).await {
            Err(_) => continue,
            Ok(None) => break,
            Ok(Some(msg)) => {
                let channel = msg.get("channel").and_then(Value::as_str).unwrap_or("");
                let data = msg.get("data").cloned().unwrap_or(Value::Null);
                if channel == ch {
                    let seq = data.get("seq").and_then(Value::as_i64).unwrap_or(0);
                    if seq <= baseline_seq {
                        continue;
                    }
                    baseline_seq = seq;
                    let kind = data.get("type").and_then(Value::as_str).unwrap_or("");
                    match kind {
                        "agent_message" if !streamed_live => {
                            if let Some(t) = data
                                .get("payload")
                                .and_then(|p| p.get("text"))
                                .and_then(Value::as_str)
                            {
                                send_update(&out, &acp_sid, "agent_message_chunk", t);
                            }
                        }
                        "tool_started" => {
                            let tool = data.get("payload").cloned().unwrap_or(Value::Null);
                            send_json(
                                &out,
                                json!({ "jsonrpc": "2.0", "method": "session/update", "params": {
                                "sessionId": acp_sid, "update": {
                                    "sessionUpdate": "tool_call",
                                    "toolCallId": tool.get("id").cloned().unwrap_or(Value::Null),
                                    "title": tool.get("toolName").and_then(Value::as_str).unwrap_or("tool"),
                                    "kind": "other", "status": "in_progress"
                                }
                            } }),
                            );
                        }
                        "tool_finished" => {
                            let tool = data.get("payload").cloned().unwrap_or(Value::Null);
                            let failed = tool
                                .get("isError")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            send_json(
                                &out,
                                json!({ "jsonrpc": "2.0", "method": "session/update", "params": {
                                "sessionId": acp_sid, "update": {
                                    "sessionUpdate": "tool_call_update",
                                    "toolCallId": tool.get("id").cloned().unwrap_or(Value::Null),
                                    "status": if failed { "failed" } else { "completed" }
                                }
                            } }),
                            );
                        }
                        "turn_completed" => {
                            let status = data
                                .get("payload")
                                .and_then(|p| p.get("status"))
                                .and_then(Value::as_str)
                                .unwrap_or("completed");
                            let stop = if status == "cancelled" || status == "aborted" {
                                "cancelled"
                            } else {
                                "end_turn"
                            };
                            if let Some(idv) = req_id {
                                send_json(
                                    &out,
                                    json!({ "jsonrpc": "2.0", "id": idv, "result": { "stopReason": stop } }),
                                );
                            }
                            return;
                        }
                        "task_cancelled" => {
                            if let Some(idv) = req_id {
                                send_json(
                                    &out,
                                    json!({ "jsonrpc": "2.0", "id": idv, "result": { "stopReason": "cancelled" } }),
                                );
                            }
                            return;
                        }
                        _ => {}
                    }
                } else if channel == ch_s
                    && data.get("kind").and_then(Value::as_str) == Some("text_delta")
                {
                    if let Some(txt) = data.get("text").and_then(Value::as_str) {
                        streamed_live = true;
                        send_update(&out, &acp_sid, "agent_message_chunk", txt);
                    }
                }
            }
        }
    }
    if let Some(idv) = req_id {
        send_json(
            &out,
            json!({ "jsonrpc": "2.0", "id": idv, "result": { "stopReason": "end_turn" } }),
        );
    }
}

fn send_json(out: &mpsc::UnboundedSender<String>, v: Value) {
    let _ = out.send(serde_json::to_string(&v).unwrap_or_default());
}

fn send_rpc_err(out: &mpsc::UnboundedSender<String>, id: Value, code: i64, msg: &str) {
    send_json(
        out,
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } }),
    );
}

fn send_update(out: &mpsc::UnboundedSender<String>, sid: &str, kind: &str, text: &str) {
    send_json(
        out,
        json!({ "jsonrpc": "2.0", "method": "session/update", "params": {
        "sessionId": sid, "update": { "sessionUpdate": kind, "content": { "type": "text", "text": text } }
    } }),
    );
}
