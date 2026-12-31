use crate::types::{RpcError, RpcResult, new_id};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{Mutex, mpsc, oneshot};

pub struct RpcPipe {
    tx: mpsc::UnboundedSender<Value>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    push_rx: Arc<Mutex<mpsc::UnboundedReceiver<Value>>>,
    closed: Arc<std::sync::atomic::AtomicBool>,
    socket_path: PathBuf,
}

impl RpcPipe {
    pub async fn connect(socket_path: &Path) -> RpcResult<Self> {
        let stream = UnixStream::connect(socket_path).await.map_err(|e| {
            RpcError::new(
                "BRIDGE_UNAVAILABLE",
                format!("connect {} failed: {}", socket_path.display(), e),
            )
        })?;
        Ok(Self::from_stream_with_path(
            stream,
            socket_path.to_path_buf(),
        ))
    }

    pub fn from_stream(stream: UnixStream) -> Self {
        Self::from_stream_with_path(stream, PathBuf::new())
    }

    pub fn from_stream_with_path(stream: UnixStream, socket_path: PathBuf) -> Self {
        let (r, w) = tokio::io::split(stream);
        Self::from_halves_with_path(r, w, socket_path)
    }

    pub fn from_halves_with_path<R, W>(r: R, w: W, socket_path: PathBuf) -> Self
    where
        R: tokio::io::AsyncRead + Unpin + Send + 'static,
        W: tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
        let (push_tx, push_rx) = mpsc::unbounded_channel::<Value>();
        let pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let mut writer = w;
        tokio::spawn(async move {
            while let Some(v) = rx.recv().await {
                if let Err(e) = crate::ndjson::write_json_line(&mut writer, &v).await {
                    if e.is::<serde_json::Error>() {
                        continue;
                    }
                    break;
                }
            }
        });

        let pending_r = pending.clone();
        let closed_r = closed.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(r);
            loop {
                let mut line = Vec::new();
                match reader.read_until(b'\n', &mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let Ok(v): serde_json::Result<Value> = serde_json::from_slice(&line) else {
                            continue;
                        };
                        if v.get("id").is_some()
                            && (v.get("result").is_some() || v.get("error").is_some())
                        {
                            if let Some(id) = v.get("id").and_then(Value::as_str)
                                && let Some(tx) = pending_r.lock().await.remove(id)
                            {
                                let _ = tx.send(v);
                            }
                        } else if v.get("type").and_then(Value::as_str) == Some("push")
                            || v.get("channel").is_some()
                        {
                            let _ = push_tx.send(v);
                        }
                    }
                }
            }
            closed_r.store(true, std::sync::atomic::Ordering::SeqCst);
            let mut map = pending_r.lock().await;
            for (_, tx) in map.drain() {
                let _ = tx.send(
                    json!({ "error": { "code": "BRIDGE_EXIT", "message": "connection closed" } }),
                );
            }
        });

        Self {
            tx,
            pending,
            push_rx: Arc::new(Mutex::new(push_rx)),
            closed,
            socket_path,
        }
    }

    pub async fn next_push(&self) -> Option<Value> {
        self.push_rx.lock().await.recv().await
    }

    pub fn socket_path(&self) -> PathBuf {
        self.socket_path.clone()
    }

    pub async fn request(&self, method: &str, params: Value, timeout_ms: u64) -> RpcResult<Value> {
        let id = new_id("req");
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id.clone(), tx);
        if self
            .tx
            .send(json!({ "id": id, "method": method, "params": params }))
            .is_err()
        {
            return Err(RpcError::new("BRIDGE_UNAVAILABLE", "pipe closed"));
        }
        match tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), rx).await {
            Ok(Ok(v)) => {
                if let Some(err) = v.get("error") {
                    let code = err
                        .get("code")
                        .and_then(Value::as_str)
                        .unwrap_or("REMOTE_ERROR")
                        .to_string();
                    let msg = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("remote error")
                        .to_string();
                    let reason = err
                        .get("reasonCode")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string());
                    let mut e = RpcError::new(&code, msg);
                    e.reason_code = reason;
                    return Err(e);
                }
                Ok(v.get("result").cloned().unwrap_or(Value::Null))
            }
            Ok(Err(_)) => Err(RpcError::new("BRIDGE_EXIT", "pipe closed before response")),
            Err(_) => Err(RpcError::new(
                "TIMEOUT",
                format!("rpc {} timed out", method),
            )),
        }
    }

    pub async fn subscribe_events(
        &self,
        channel: &str,
        task_id: Option<&str>,
        after_seq: i64,
    ) -> RpcResult<Value> {
        self.request("bridge.subscribe", json!({
            "channel": channel, "subscriptionId": channel, "method": "events.subscribe",
            "params": { "taskId": task_id, "channel": channel, "afterSeq": after_seq }, "afterSeq": after_seq
        }), 10_000).await
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ndjson::{NdjsonReader, write_json_line};
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;

    fn make_pipe() -> (RpcPipe, tokio::io::DuplexStream) {
        let (client, server) = tokio::io::duplex(8192);
        let (r, w) = tokio::io::split(client);
        let pipe = RpcPipe::from_halves_with_path(r, w, PathBuf::from("/tmp/test-rpc.sock"));
        (pipe, server)
    }

    #[tokio::test]
    async fn request_correlates_out_of_order_responses_and_tracks_socket_path() {
        let (pipe, server) = make_pipe();
        assert_eq!(pipe.socket_path(), PathBuf::from("/tmp/test-rpc.sock"));
        assert!(!pipe.is_closed());

        let (sr, mut sw) = tokio::io::split(server);
        let mut reader = NdjsonReader::new(sr);

        let server_task = tokio::spawn(async move {
            let req1 = reader.next_value().await.unwrap().unwrap();
            let req2 = reader.next_value().await.unwrap().unwrap();
            assert_eq!(req1["method"], "first");
            assert_eq!(req2["method"], "second");

            // Reply out of order: second before first.
            write_json_line(
                &mut sw,
                &json!({ "id": req2["id"], "result": { "order": 2 } }),
            )
            .await
            .unwrap();
            write_json_line(
                &mut sw,
                &json!({ "id": req1["id"], "result": { "order": 1 } }),
            )
            .await
            .unwrap();
        });

        let (res1, res2) = tokio::join!(
            pipe.request("first", json!({ "a": 1 }), 5_000),
            pipe.request("second", json!({ "b": 2 }), 5_000),
        );

        assert_eq!(res1.unwrap(), json!({ "order": 1 }));
        assert_eq!(res2.unwrap(), json!({ "order": 2 }));
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn request_parses_remote_error_codes_and_defaults() {
        let (pipe, server) = make_pipe();
        let (sr, mut sw) = tokio::io::split(server);
        let mut reader = NdjsonReader::new(sr);

        let server_task = tokio::spawn(async move {
            let req1 = reader.next_value().await.unwrap().unwrap();
            write_json_line(
                &mut sw,
                &json!({
                    "id": req1["id"],
                    "error": {
                        "code": "INVALID_INPUT",
                        "message": "bad task id",
                        "reasonCode": "task_not_found"
                    }
                }),
            )
            .await
            .unwrap();

            let req2 = reader.next_value().await.unwrap().unwrap();
            write_json_line(&mut sw, &json!({ "id": req2["id"], "error": {} }))
                .await
                .unwrap();
        });

        let err1 = pipe
            .request("task.get", json!({}), 5_000)
            .await
            .unwrap_err();
        assert_eq!(err1.code, "INVALID_INPUT");
        assert_eq!(err1.message, "bad task id");
        assert_eq!(err1.reason_code.as_deref(), Some("task_not_found"));

        let err2 = pipe
            .request("task.get", json!({}), 5_000)
            .await
            .unwrap_err();
        assert_eq!(err2.code, "REMOTE_ERROR");
        assert_eq!(err2.message, "remote error");
        assert_eq!(err2.reason_code, None);

        server_task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn request_times_out_under_paused_time() {
        let (pipe, _server) = make_pipe();
        let start = tokio::time::Instant::now();

        let err = pipe
            .request("slow.method", json!({}), 2_500)
            .await
            .unwrap_err();

        assert_eq!(err.code, "TIMEOUT");
        assert!(err.message.contains("slow.method"));
        assert!(start.elapsed() >= Duration::from_millis(2_500));
    }

    #[tokio::test]
    async fn push_routing_and_malformed_frames() {
        let (pipe, mut server) = make_pipe();

        // Malformed JSON frame should be ignored without breaking push/request handling.
        server.write_all(b"not valid json\n").await.unwrap();
        write_json_line(
            &mut server,
            &json!({ "type": "push", "data": { "k": "typed" } }),
        )
        .await
        .unwrap();
        write_json_line(
            &mut server,
            &json!({ "channel": "events", "data": { "k": "channeled" } }),
        )
        .await
        .unwrap();
        server.flush().await.unwrap();

        let p1 = pipe.next_push().await.unwrap();
        assert_eq!(p1["data"]["k"], "typed");
        let p2 = pipe.next_push().await.unwrap();
        assert_eq!(p2["channel"], "events");
        assert_eq!(p2["data"]["k"], "channeled");
    }

    #[tokio::test]
    async fn eof_marks_closed_and_fails_pending_requests_with_bridge_exit() {
        let (pipe, server) = make_pipe();
        let (sr, sw) = tokio::io::split(server);
        let mut reader = NdjsonReader::new(sr);

        let server_task = tokio::spawn(async move {
            let _req = reader.next_value().await.unwrap().unwrap();
            // Drop both halves to trigger EOF on the client reader.
            drop(sw);
            drop(reader);
        });

        let err = pipe
            .request("pending.call", json!({}), 5_000)
            .await
            .unwrap_err();
        assert_eq!(err.code, "BRIDGE_EXIT");
        assert!(pipe.is_closed());
        assert!(pipe.next_push().await.is_none());
        server_task.await.unwrap();
    }
}
