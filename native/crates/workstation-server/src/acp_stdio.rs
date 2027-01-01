use crate::rpc_pipe::RpcPipe;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, mpsc};

/// Connector for opening control and watch [`RpcPipe`] connections.
pub trait PipeConnector: Send + Sync + 'static {
    fn connect(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<RpcPipe>> + Send + '_>>;
}

struct UnixPipeConnector {
    socket_path: PathBuf,
}

impl PipeConnector for UnixPipeConnector {
    fn connect(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<RpcPipe>> + Send + '_>> {
        Box::pin(async move {
            RpcPipe::connect(&self.socket_path)
                .await
                .map_err(|e| anyhow::anyhow!("{}", e))
        })
    }
}

/// Pure Rust ACP v1 stdio server for Tern native chat (`tern acp workstation-omp`).
pub async fn run_acp_stdio(
    socket_path: PathBuf,
    default_cwd: String,
    driver_kind: String,
) -> anyhow::Result<()> {
    let connector = Arc::new(UnixPipeConnector { socket_path });
    run_acp_stdio_with_io(
        BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
        connector,
        default_cwd,
        driver_kind,
    )
    .await
}

/// Generic ACP v1 stdio server loop parameterized over async I/O streams and a [`PipeConnector`].
pub(crate) async fn run_acp_stdio_with_io<R, W, C>(
    mut reader: R,
    mut writer: W,
    connector: Arc<C>,
    default_cwd: String,
    driver_kind: String,
) -> anyhow::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
    C: PipeConnector,
{
    let rpc = Arc::new(connector.connect().await?);

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    let writer_task = tokio::spawn(async move {
        while let Some(line) = out_rx.recv().await {
            let mut b = line.into_bytes();
            b.push(b'\n');
            if writer.write_all(&b).await.is_err() || writer.flush().await.is_err() {
                break;
            }
        }
        let _ = writer.flush().await;
    });

    let sessions: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));

    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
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
        let connector_c = connector.clone();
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
                                "promptCapabilities": { "image": true, "audio": false, "embeddedContext": true },
                                "mcpCapabilities": { "http": true, "sse": true }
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
                    let mcp_servers = params
                        .get("mcpServers")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let res = rpc_c.request("workstation.launch", json!({
                        "goal": format!("Tern native chat session ({})", cwd), "title": "Tern 原生会话 (workstation-omp)",
                        "mode": "session", "autoStart": false, "cwd": cwd, "driverKind": "omp-rpc",
                        "driverCommand": Value::Null,
                        "mcpServers": mcp_servers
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
                    if let Ok(v) = ev_res
                        && let Some(evs) = v.get("events").and_then(Value::as_array)
                    {
                        for e in evs {
                            let kind = e.get("type").and_then(Value::as_str).unwrap_or("");
                            let payload = e.get("payload").cloned().unwrap_or(Value::Null);
                            if kind == "agent_message" {
                                if let Some(txt) = payload.get("text").and_then(Value::as_str) {
                                    send_update(&out_c, &sid, "agent_message_chunk", txt);
                                }
                            } else if kind == "prompt_submitted"
                                && let Some(txt) = payload.get("text").and_then(Value::as_str)
                            {
                                send_json(
                                    &out_c,
                                    json!({ "jsonrpc": "2.0", "method": "session/update", "params": {
                                            "sessionId": sid, "update": { "sessionUpdate": "user_message_chunk", "content": { "type": "text", "text": txt } }
                                        } }),
                                );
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
                    let (text, attachments) =
                        parse_acp_prompt_blocks(params.get("prompt").and_then(Value::as_array));

                    // Open dedicated UDS watch connection BEFORE submitting prompt so no settle event is missed.
                    let (watch_ready_tx, watch_ready_rx) = tokio::sync::oneshot::channel();
                    {
                        let out_w = out_c.clone();
                        let acp_sid_w = acp_sid_clone(&sid);
                        let tid_w = tid.clone();
                        let req_id_w = id.clone();
                        let connector_w = connector_c.clone();
                        tokio::spawn(async move {
                            watch_prompt_stream(
                                tid_w,
                                acp_sid_w,
                                req_id_w,
                                out_w,
                                watch_ready_tx,
                                connector_w,
                            )
                            .await;
                        });
                    }
                    let _ = watch_ready_rx.await;

                    let mut submit_params = json!({ "taskId": tid, "text": text, "mode": "auto" });
                    if !attachments.is_empty() {
                        submit_params["attachments"] =
                            serde_json::to_value(&attachments).unwrap_or_else(|_| json!([]));
                    }
                    let sub_res = rpc_c.request("prompt.submit", submit_params, 15_000).await;
                    if let Err(e) = sub_res
                        && let Some(idv) = id
                    {
                        send_rpc_err(&out_c, idv, -32603, &e.message);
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
    drop(out_tx);
    let _ = writer_task.await;
    Ok(())
}

fn acp_sid_clone(s: &str) -> String {
    s.to_string()
}

fn parse_acp_prompt_blocks(
    blocks: Option<&Vec<Value>>,
) -> (String, Vec<crate::types::PromptAttachment>) {
    let Some(arr) = blocks else {
        return (String::new(), Vec::new());
    };
    let mut text_parts: Vec<String> = Vec::new();
    let mut attachments: Vec<crate::types::PromptAttachment> = Vec::new();
    for b in arr {
        let btype = b.get("type").and_then(Value::as_str).unwrap_or("");
        match btype {
            "image" => {
                let data = b
                    .get("data")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let mime_type = b
                    .get("mimeType")
                    .or_else(|| b.get("mime_type"))
                    .and_then(Value::as_str)
                    .unwrap_or("image/png")
                    .to_string();
                let name = b.get("name").and_then(Value::as_str).map(str::to_string);
                if !data.is_empty() {
                    attachments.push(crate::types::PromptAttachment::Image {
                        data,
                        mime_type,
                        name,
                        byte_size: None,
                    });
                }
            }
            "resource" => {
                let res = b.get("resource").unwrap_or(b);
                let uri = res.get("uri").and_then(Value::as_str).map(str::to_string);
                let mime_type = res
                    .get("mimeType")
                    .or_else(|| res.get("mime_type"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let content = res.get("text").and_then(Value::as_str).map(str::to_string);
                let name = res
                    .get("name")
                    .or_else(|| b.get("name"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let path = uri
                    .as_deref()
                    .and_then(|u| u.strip_prefix("file://"))
                    .or(uri.as_deref())
                    .or(name.as_deref())
                    .unwrap_or("embedded-resource")
                    .to_string();
                attachments.push(crate::types::PromptAttachment::File {
                    path,
                    name,
                    uri,
                    mime_type,
                    content,
                });
            }
            "resource_link" => {
                let uri = b.get("uri").and_then(Value::as_str).map(str::to_string);
                let name = b.get("name").and_then(Value::as_str).map(str::to_string);
                let mime_type = b
                    .get("mimeType")
                    .or_else(|| b.get("mime_type"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let path = uri
                    .as_deref()
                    .and_then(|u| u.strip_prefix("file://"))
                    .or(name.as_deref())
                    .unwrap_or("")
                    .to_string();
                if !path.is_empty() || uri.is_some() {
                    attachments.push(crate::types::PromptAttachment::File {
                        path,
                        name,
                        uri,
                        mime_type,
                        content: None,
                    });
                }
            }
            _ => {
                if let Some(txt) = b.get("text").and_then(Value::as_str) {
                    text_parts.push(txt.to_string());
                }
            }
        }
    }
    (text_parts.join("\n"), attachments)
}

async fn watch_prompt_stream<C: PipeConnector>(
    tid: String,
    acp_sid: String,
    req_id: Option<Value>,
    out: mpsc::UnboundedSender<String>,
    ready: tokio::sync::oneshot::Sender<()>,
    connector: Arc<C>,
) {
    let pipe = match connector.connect().await {
        Ok(p) => p,
        Err(_) => {
            let _ = ready.send(());
            if let Some(idv) = req_id {
                send_rpc_err(&out, idv, -32603, "watch socket unavailable");
            }
            return;
        }
    };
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
        && let Some(arr) = h.get("events").and_then(Value::as_array)
    {
        for e in arr {
            if let Some(s) = e.get("seq").and_then(Value::as_i64)
                && s > baseline_seq
            {
                baseline_seq = s;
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
                    && let Some(txt) = data.get("text").and_then(Value::as_str)
                {
                    streamed_live = true;
                    send_update(&out, &acp_sid, "agent_message_chunk", txt);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ndjson::{NdjsonReader, write_json_line};
    use std::collections::VecDeque;

    struct MockPipeConnector {
        pipes: Mutex<VecDeque<anyhow::Result<RpcPipe>>>,
    }

    impl MockPipeConnector {
        fn new(pipes: Vec<anyhow::Result<RpcPipe>>) -> Arc<Self> {
            Arc::new(Self {
                pipes: Mutex::new(pipes.into()),
            })
        }
    }

    impl PipeConnector for MockPipeConnector {
        fn connect(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<RpcPipe>> + Send + '_>> {
            Box::pin(async move {
                self.pipes
                    .lock()
                    .await
                    .pop_front()
                    .unwrap_or_else(|| Err(anyhow::anyhow!("no mock pipe available")))
            })
        }
    }

    fn make_pipe_pair() -> (RpcPipe, tokio::io::DuplexStream) {
        let (client, server) = tokio::io::duplex(16384);
        let (r, w) = tokio::io::split(client);
        let pipe = RpcPipe::from_halves_with_path(r, w, PathBuf::from("/tmp/acp-test.sock"));
        (pipe, server)
    }

    #[tokio::test]
    async fn initialize_authenticate_unknown_method_and_malformed_frames() {
        let (control_pipe, _control_server) = make_pipe_pair();
        let connector = MockPipeConnector::new(vec![Ok(control_pipe)]);

        let (mut in_tx, in_rx) = tokio::io::duplex(4096);
        let (out_tx, out_rx) = tokio::io::duplex(4096);
        let mut out_reader = NdjsonReader::new(out_rx);

        let acp_task = tokio::spawn(run_acp_stdio_with_io(
            BufReader::new(in_rx),
            out_tx,
            connector,
            "/tmp/default".to_string(),
            "omp-rpc".to_string(),
        ));

        // Malformed JSON and empty-method frames must be skipped without closing the loop.
        in_tx.write_all(b"{malformed json\n").await.unwrap();
        write_json_line(&mut in_tx, &json!({ "jsonrpc": "2.0", "id": 0 }))
            .await
            .unwrap();
        write_json_line(
            &mut in_tx,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        )
        .await
        .unwrap();
        let init_resp = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(init_resp["id"], 1);
        assert_eq!(init_resp["result"]["protocolVersion"], 1);
        assert_eq!(
            init_resp["result"]["agentCapabilities"]["loadSession"],
            true
        );
        assert_eq!(
            init_resp["result"]["agentCapabilities"]["mcpCapabilities"]["http"],
            true
        );
        assert_eq!(
            init_resp["result"]["agentCapabilities"]["mcpCapabilities"]["sse"],
            true
        );
        assert_eq!(init_resp["result"]["agentInfo"]["name"], "workstation-omp");

        write_json_line(
            &mut in_tx,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "authenticate", "params": {} }),
        )
        .await
        .unwrap();
        let auth_resp = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(auth_resp["id"], 2);
        assert_eq!(auth_resp["result"], json!({}));

        write_json_line(
            &mut in_tx,
            &json!({ "jsonrpc": "2.0", "id": 3, "method": "does/not/exist" }),
        )
        .await
        .unwrap();
        let err_resp = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(err_resp["id"], 3);
        assert_eq!(err_resp["error"]["code"], -32601);
        assert!(
            err_resp["error"]["message"]
                .as_str()
                .unwrap()
                .contains("does/not/exist")
        );

        drop(in_tx);
        acp_task.await.unwrap().unwrap();
        assert_eq!(out_reader.next_value().await.unwrap(), None);
    }

    #[tokio::test]
    async fn session_new_handles_success_missing_task_id_and_rpc_error() {
        let (control_pipe, control_server) = make_pipe_pair();
        let connector = MockPipeConnector::new(vec![Ok(control_pipe)]);

        let (sr, mut sw) = tokio::io::split(control_server);
        let mut srv_reader = NdjsonReader::new(sr);
        let server_task = tokio::spawn(async move {
            // 1. Success with explicit cwd and mcpServers
            let r1 = srv_reader.next_value().await.unwrap().unwrap();
            assert_eq!(r1["method"], "workstation.launch");
            assert_eq!(r1["params"]["cwd"], "/custom/dir");
            assert_eq!(
                r1["params"]["mcpServers"],
                json!([{ "type": "http", "name": "docs", "url": "https://mcp.example.com", "headers": [] }])
            );
            write_json_line(
                &mut sw,
                &json!({ "id": r1["id"], "result": { "taskId": "task-1" } }),
            )
            .await
            .unwrap();

            // 2. Missing taskId with default cwd
            let r2 = srv_reader.next_value().await.unwrap().unwrap();
            assert_eq!(r2["method"], "workstation.launch");
            assert_eq!(r2["params"]["cwd"], "/default/dir");
            write_json_line(&mut sw, &json!({ "id": r2["id"], "result": {} }))
                .await
                .unwrap();

            // 3. RPC error
            let r3 = srv_reader.next_value().await.unwrap().unwrap();
            assert_eq!(r3["method"], "workstation.launch");
            write_json_line(
                &mut sw,
                &json!({ "id": r3["id"], "error": { "code": "INTERNAL", "message": "launch failed" } }),
            )
            .await
            .unwrap();
        });

        let (mut in_tx, in_rx) = tokio::io::duplex(4096);
        let (out_tx, out_rx) = tokio::io::duplex(4096);
        let mut out_reader = NdjsonReader::new(out_rx);

        let acp_task = tokio::spawn(run_acp_stdio_with_io(
            BufReader::new(in_rx),
            out_tx,
            connector,
            "/default/dir".to_string(),
            "omp-rpc".to_string(),
        ));

        write_json_line(
            &mut in_tx,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "session/new",
                "params": {
                    "cwd": "/custom/dir",
                    "mcpServers": [{ "type": "http", "name": "docs", "url": "https://mcp.example.com", "headers": [] }]
                }
            }),
        )
        .await
        .unwrap();
        let resp1 = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(resp1["id"], 1);
        assert_eq!(resp1["result"]["sessionId"], "task-1");

        write_json_line(
            &mut in_tx,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {} }),
        )
        .await
        .unwrap();
        let resp2 = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(resp2["id"], 2);
        assert_eq!(resp2["error"]["code"], -32603);
        assert_eq!(resp2["error"]["message"], "launch returned no taskId");

        write_json_line(
            &mut in_tx,
            &json!({ "jsonrpc": "2.0", "id": 3, "method": "session/new", "params": {} }),
        )
        .await
        .unwrap();
        let resp3 = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(resp3["id"], 3);
        assert_eq!(resp3["error"]["code"], -32603);
        assert_eq!(resp3["error"]["message"], "launch failed");

        drop(in_tx);
        acp_task.await.unwrap().unwrap();
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn session_load_and_resume_replay_history_and_fallback_on_task_get_error() {
        let (control_pipe, control_server) = make_pipe_pair();
        let connector = MockPipeConnector::new(vec![Ok(control_pipe)]);

        let (sr, mut sw) = tokio::io::split(control_server);
        let mut srv_reader = NdjsonReader::new(sr);
        let server_task = tokio::spawn(async move {
            // session/load -> task.get resolves sid-1 -> resolved-tid
            let r1 = srv_reader.next_value().await.unwrap().unwrap();
            assert_eq!(r1["method"], "task.get");
            assert_eq!(r1["params"]["taskId"], "sid-1");
            write_json_line(
                &mut sw,
                &json!({ "id": r1["id"], "result": { "task": { "id": "resolved-tid" } } }),
            )
            .await
            .unwrap();

            let r2 = srv_reader.next_value().await.unwrap().unwrap();
            assert_eq!(r2["method"], "context.events");
            assert_eq!(r2["params"]["taskId"], "resolved-tid");
            write_json_line(
                &mut sw,
                &json!({
                    "id": r2["id"],
                    "result": {
                        "events": [
                            { "type": "prompt_submitted", "payload": { "text": "hello" } },
                            { "type": "agent_message", "payload": { "text": "world" } },
                            { "type": "ignored_event", "payload": {} }
                        ]
                    }
                }),
            )
            .await
            .unwrap();

            // session/resume -> task.get fails, falls back to sid-2
            let r3 = srv_reader.next_value().await.unwrap().unwrap();
            assert_eq!(r3["method"], "task.get");
            write_json_line(
                &mut sw,
                &json!({ "id": r3["id"], "error": { "code": "NOT_FOUND", "message": "missing" } }),
            )
            .await
            .unwrap();

            let r4 = srv_reader.next_value().await.unwrap().unwrap();
            assert_eq!(r4["method"], "context.events");
            assert_eq!(r4["params"]["taskId"], "sid-2");
            write_json_line(
                &mut sw,
                &json!({
                    "id": r4["id"],
                    "result": {
                        "events": [
                            { "type": "agent_message", "payload": { "text": "resumed" } }
                        ]
                    }
                }),
            )
            .await
            .unwrap();
        });

        let (mut in_tx, in_rx) = tokio::io::duplex(4096);
        let (out_tx, out_rx) = tokio::io::duplex(4096);
        let mut out_reader = NdjsonReader::new(out_rx);

        let acp_task = tokio::spawn(run_acp_stdio_with_io(
            BufReader::new(in_rx),
            out_tx,
            connector,
            "/tmp".to_string(),
            "omp-rpc".to_string(),
        ));

        write_json_line(
            &mut in_tx,
            &json!({ "jsonrpc": "2.0", "id": 10, "method": "session/load", "params": { "sessionId": "sid-1" } }),
        )
        .await
        .unwrap();

        let u1 = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(u1["method"], "session/update");
        assert_eq!(u1["params"]["sessionId"], "sid-1");
        assert_eq!(
            u1["params"]["update"]["sessionUpdate"],
            "user_message_chunk"
        );
        assert_eq!(u1["params"]["update"]["content"]["text"], "hello");

        let u2 = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(
            u2["params"]["update"]["sessionUpdate"],
            "agent_message_chunk"
        );
        assert_eq!(u2["params"]["update"]["content"]["text"], "world");

        let resp_load = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(resp_load["id"], 10);
        assert_eq!(resp_load["result"]["sessionId"], "sid-1");

        write_json_line(
            &mut in_tx,
            &json!({ "jsonrpc": "2.0", "id": 11, "method": "session/resume", "params": { "sessionId": "sid-2" } }),
        )
        .await
        .unwrap();

        let u3 = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(u3["params"]["sessionId"], "sid-2");
        assert_eq!(
            u3["params"]["update"]["sessionUpdate"],
            "agent_message_chunk"
        );
        assert_eq!(u3["params"]["update"]["content"]["text"], "resumed");

        let resp_resume = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(resp_resume["id"], 11);
        assert_eq!(resp_resume["result"]["sessionId"], "sid-2");

        drop(in_tx);
        acp_task.await.unwrap().unwrap();
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn session_prompt_live_stream_tools_and_turn_completed() {
        let (control_pipe, control_server) = make_pipe_pair();
        let (watch_pipe, watch_server) = make_pipe_pair();
        let connector = MockPipeConnector::new(vec![Ok(control_pipe), Ok(watch_pipe)]);

        let (csr, mut csw) = tokio::io::split(control_server);
        let mut ctrl_reader = NdjsonReader::new(csr);
        let (prompt_submitted_tx, prompt_submitted_rx) = tokio::sync::oneshot::channel();

        let ctrl_task = tokio::spawn(async move {
            let launch = ctrl_reader.next_value().await.unwrap().unwrap();
            assert_eq!(launch["method"], "workstation.launch");
            write_json_line(
                &mut csw,
                &json!({ "id": launch["id"], "result": { "taskId": "task-live" } }),
            )
            .await
            .unwrap();

            let submit = ctrl_reader.next_value().await.unwrap().unwrap();
            assert_eq!(submit["method"], "prompt.submit");
            assert_eq!(submit["params"]["taskId"], "task-live");
            assert_eq!(submit["params"]["text"], "line one\nline two");
            write_json_line(
                &mut csw,
                &json!({ "id": submit["id"], "result": { "ok": true } }),
            )
            .await
            .unwrap();
            let _ = prompt_submitted_tx.send(());
        });

        let (wsr, mut wsw) = tokio::io::split(watch_server);
        let mut watch_reader = NdjsonReader::new(wsr);
        let watch_task = tokio::spawn(async move {
            let sub1 = watch_reader.next_value().await.unwrap().unwrap();
            assert_eq!(sub1["method"], "bridge.subscribe");
            let ch = sub1["params"]["channel"].as_str().unwrap().to_string();
            write_json_line(&mut wsw, &json!({ "id": sub1["id"], "result": {} }))
                .await
                .unwrap();

            let ov = watch_reader.next_value().await.unwrap().unwrap();
            assert_eq!(ov["method"], "overview.subscribe");
            let ch_s = ov["params"]["channel"].as_str().unwrap().to_string();
            write_json_line(&mut wsw, &json!({ "id": ov["id"], "result": {} }))
                .await
                .unwrap();

            let hist = watch_reader.next_value().await.unwrap().unwrap();
            assert_eq!(hist["method"], "context.events");
            write_json_line(
                &mut wsw,
                &json!({
                    "id": hist["id"],
                    "result": { "events": [{ "seq": 5, "type": "agent_message" }] }
                }),
            )
            .await
            .unwrap();

            let unsub = watch_reader.next_value().await.unwrap().unwrap();
            assert_eq!(unsub["method"], "bridge.unsubscribe");
            write_json_line(&mut wsw, &json!({ "id": unsub["id"], "result": {} }))
                .await
                .unwrap();

            let sub2 = watch_reader.next_value().await.unwrap().unwrap();
            assert_eq!(sub2["method"], "bridge.subscribe");
            assert_eq!(sub2["params"]["afterSeq"], 5);
            write_json_line(&mut wsw, &json!({ "id": sub2["id"], "result": {} }))
                .await
                .unwrap();

            prompt_submitted_rx.await.unwrap();

            // Stale seq <= 5 must be ignored.
            write_json_line(
                &mut wsw,
                &json!({ "type": "push", "channel": ch, "data": { "seq": 5, "type": "agent_message", "payload": { "text": "stale" } } }),
            )
            .await
            .unwrap();
            // Live text_delta sets streamed_live = true.
            write_json_line(
                &mut wsw,
                &json!({ "type": "push", "channel": ch_s, "data": { "kind": "text_delta", "text": "delta-chunk" } }),
            )
            .await
            .unwrap();
            // Subsequent agent_message must be suppressed because streamed_live is true.
            write_json_line(
                &mut wsw,
                &json!({ "type": "push", "channel": ch, "data": { "seq": 6, "type": "agent_message", "payload": { "text": "dup" } } }),
            )
            .await
            .unwrap();
            // tool_started -> tool_call
            write_json_line(
                &mut wsw,
                &json!({ "type": "push", "channel": ch, "data": { "seq": 7, "type": "tool_started", "payload": { "id": "tc-1", "toolName": "bash" } } }),
            )
            .await
            .unwrap();
            // tool_finished (success) -> tool_call_update completed
            write_json_line(
                &mut wsw,
                &json!({ "type": "push", "channel": ch, "data": { "seq": 8, "type": "tool_finished", "payload": { "id": "tc-1", "isError": false } } }),
            )
            .await
            .unwrap();
            // tool_finished (error) -> tool_call_update failed
            write_json_line(
                &mut wsw,
                &json!({ "type": "push", "channel": ch, "data": { "seq": 9, "type": "tool_finished", "payload": { "id": "tc-2", "isError": true } } }),
            )
            .await
            .unwrap();
            // turn_completed -> end_turn
            write_json_line(
                &mut wsw,
                &json!({ "type": "push", "channel": ch, "data": { "seq": 10, "type": "turn_completed", "payload": { "status": "completed" } } }),
            )
            .await
            .unwrap();
        });

        let (mut in_tx, in_rx) = tokio::io::duplex(4096);
        let (out_tx, out_rx) = tokio::io::duplex(4096);
        let mut out_reader = NdjsonReader::new(out_rx);

        let acp_task = tokio::spawn(run_acp_stdio_with_io(
            BufReader::new(in_rx),
            out_tx,
            connector,
            "/tmp".to_string(),
            "omp-rpc".to_string(),
        ));

        // Create session first.
        write_json_line(
            &mut in_tx,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "session/new", "params": {} }),
        )
        .await
        .unwrap();
        let new_resp = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(new_resp["result"]["sessionId"], "task-live");

        // Submit prompt.
        write_json_line(
            &mut in_tx,
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "session/prompt",
                "params": {
                    "sessionId": "task-live",
                    "prompt": [{ "text": "line one" }, { "text": "line two" }]
                }
            }),
        )
        .await
        .unwrap();

        let delta = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(
            delta["params"]["update"]["sessionUpdate"],
            "agent_message_chunk"
        );
        assert_eq!(delta["params"]["update"]["content"]["text"], "delta-chunk");

        let tc = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(tc["params"]["update"]["sessionUpdate"], "tool_call");
        assert_eq!(tc["params"]["update"]["toolCallId"], "tc-1");
        assert_eq!(tc["params"]["update"]["title"], "bash");
        assert_eq!(tc["params"]["update"]["status"], "in_progress");

        let tc_ok = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(
            tc_ok["params"]["update"]["sessionUpdate"],
            "tool_call_update"
        );
        assert_eq!(tc_ok["params"]["update"]["toolCallId"], "tc-1");
        assert_eq!(tc_ok["params"]["update"]["status"], "completed");

        let tc_fail = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(
            tc_fail["params"]["update"]["sessionUpdate"],
            "tool_call_update"
        );
        assert_eq!(tc_fail["params"]["update"]["toolCallId"], "tc-2");
        assert_eq!(tc_fail["params"]["update"]["status"], "failed");

        let done = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(done["id"], 2);
        assert_eq!(done["result"]["stopReason"], "end_turn");

        drop(in_tx);
        acp_task.await.unwrap().unwrap();
        ctrl_task.await.unwrap();
        watch_task.await.unwrap();
    }

    #[tokio::test]
    async fn session_prompt_unknown_session_watch_error_and_cancel() {
        let (control_pipe, control_server) = make_pipe_pair();
        let (watch_pipe, watch_server) = make_pipe_pair();
        let connector = MockPipeConnector::new(vec![
            Ok(control_pipe),
            Err(anyhow::anyhow!("watch down")),
            Ok(watch_pipe),
        ]);

        let (csr, mut csw) = tokio::io::split(control_server);
        let mut ctrl_reader = NdjsonReader::new(csr);
        let (interrupted_tx, interrupted_rx) = tokio::sync::oneshot::channel();

        let ctrl_task = tokio::spawn(async move {
            let launch = ctrl_reader.next_value().await.unwrap().unwrap();
            write_json_line(
                &mut csw,
                &json!({ "id": launch["id"], "result": { "taskId": "task-c" } }),
            )
            .await
            .unwrap();

            // First prompt (after watch connect error): prompt.submit succeeds.
            let sub1 = ctrl_reader.next_value().await.unwrap().unwrap();
            assert_eq!(sub1["method"], "prompt.submit");
            write_json_line(&mut csw, &json!({ "id": sub1["id"], "result": {} }))
                .await
                .unwrap();

            // Second prompt: prompt.submit succeeds, then session/cancel sends turn.interrupt.
            let sub2 = ctrl_reader.next_value().await.unwrap().unwrap();
            assert_eq!(sub2["method"], "prompt.submit");
            write_json_line(&mut csw, &json!({ "id": sub2["id"], "result": {} }))
                .await
                .unwrap();

            let interrupt = ctrl_reader.next_value().await.unwrap().unwrap();
            assert_eq!(interrupt["method"], "turn.interrupt");
            assert_eq!(interrupt["params"]["taskId"], "task-c");
            write_json_line(&mut csw, &json!({ "id": interrupt["id"], "result": {} }))
                .await
                .unwrap();
            let _ = interrupted_tx.send(());
        });

        let (wsr, mut wsw) = tokio::io::split(watch_server);
        let mut watch_reader = NdjsonReader::new(wsr);
        let watch_task = tokio::spawn(async move {
            let sub1 = watch_reader.next_value().await.unwrap().unwrap();
            let ch = sub1["params"]["channel"].as_str().unwrap().to_string();
            write_json_line(&mut wsw, &json!({ "id": sub1["id"], "result": {} }))
                .await
                .unwrap();
            let ov = watch_reader.next_value().await.unwrap().unwrap();
            write_json_line(&mut wsw, &json!({ "id": ov["id"], "result": {} }))
                .await
                .unwrap();
            let hist = watch_reader.next_value().await.unwrap().unwrap();
            write_json_line(
                &mut wsw,
                &json!({ "id": hist["id"], "result": { "events": [] } }),
            )
            .await
            .unwrap();
            let unsub = watch_reader.next_value().await.unwrap().unwrap();
            write_json_line(&mut wsw, &json!({ "id": unsub["id"], "result": {} }))
                .await
                .unwrap();
            let sub2 = watch_reader.next_value().await.unwrap().unwrap();
            write_json_line(&mut wsw, &json!({ "id": sub2["id"], "result": {} }))
                .await
                .unwrap();

            // Emit agent_message without prior text_delta (!streamed_live path).
            write_json_line(
                &mut wsw,
                &json!({ "type": "push", "channel": ch, "data": { "seq": 1, "type": "agent_message", "payload": { "text": "fallback-msg" } } }),
            )
            .await
            .unwrap();

            interrupted_rx.await.unwrap();
            write_json_line(
                &mut wsw,
                &json!({ "type": "push", "channel": ch, "data": { "seq": 2, "type": "task_cancelled", "payload": {} } }),
            )
            .await
            .unwrap();
        });

        let (mut in_tx, in_rx) = tokio::io::duplex(4096);
        let (out_tx, out_rx) = tokio::io::duplex(4096);
        let mut out_reader = NdjsonReader::new(out_rx);

        let acp_task = tokio::spawn(run_acp_stdio_with_io(
            BufReader::new(in_rx),
            out_tx,
            connector,
            "/tmp".to_string(),
            "omp-rpc".to_string(),
        ));

        // Unknown sessionId returns -32602.
        write_json_line(
            &mut in_tx,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "session/prompt", "params": { "sessionId": "nope", "prompt": [] } }),
        )
        .await
        .unwrap();
        let unk = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(unk["id"], 1);
        assert_eq!(unk["error"]["code"], -32602);

        // Register session.
        write_json_line(
            &mut in_tx,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {} }),
        )
        .await
        .unwrap();
        let _ = out_reader.next_value().await.unwrap().unwrap();

        // Watch connect failure emits -32603 "watch socket unavailable".
        write_json_line(
            &mut in_tx,
            &json!({ "jsonrpc": "2.0", "id": 3, "method": "session/prompt", "params": { "sessionId": "task-c", "prompt": [{ "text": "a" }] } }),
        )
        .await
        .unwrap();
        let werr = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(werr["id"], 3);
        assert_eq!(werr["error"]["code"], -32603);
        assert_eq!(werr["error"]["message"], "watch socket unavailable");

        // Second prompt receives agent_message fallback, then gets cancelled via session/cancel.
        write_json_line(
            &mut in_tx,
            &json!({ "jsonrpc": "2.0", "id": 4, "method": "session/prompt", "params": { "sessionId": "task-c", "prompt": [{ "text": "b" }] } }),
        )
        .await
        .unwrap();
        let msg = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(
            msg["params"]["update"]["sessionUpdate"],
            "agent_message_chunk"
        );
        assert_eq!(msg["params"]["update"]["content"]["text"], "fallback-msg");

        write_json_line(
            &mut in_tx,
            &json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": "task-c" } }),
        )
        .await
        .unwrap();
        let cancelled = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(cancelled["id"], 4);
        assert_eq!(cancelled["result"]["stopReason"], "cancelled");

        drop(in_tx);
        acp_task.await.unwrap().unwrap();
        ctrl_task.await.unwrap();
        watch_task.await.unwrap();
    }
}
