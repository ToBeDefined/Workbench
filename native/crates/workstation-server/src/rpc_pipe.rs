use crate::types::{new_id, RpcError, RpcResult};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot, Mutex};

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
                let mut b = match serde_json::to_vec(&v) {
                    Ok(b) => b,
                    Err(_) => continue,
                };
                b.push(b'\n');
                if writer.write_all(&b).await.is_err() || writer.flush().await.is_err() {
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
                            if let Some(id) = v.get("id").and_then(Value::as_str) {
                                if let Some(tx) = pending_r.lock().await.remove(id) {
                                    let _ = tx.send(v);
                                }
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
