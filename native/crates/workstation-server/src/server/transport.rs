use crate::ndjson::{NdjsonReader, write_json_line};
use futures::{SinkExt, StreamExt};
use parking_lot::Mutex as StdMutex;
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;

pub enum BoxedIo {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::server::TlsStream<TcpStream>>),
}

impl AsyncRead for BoxedIo {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            BoxedIo::Plain(s) => Pin::new(s).poll_read(cx, buf),
            BoxedIo::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for BoxedIo {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            BoxedIo::Plain(s) => Pin::new(s).poll_write(cx, data),
            BoxedIo::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, data),
        }
    }
    fn poll_flush(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            BoxedIo::Plain(s) => Pin::new(s).poll_flush(cx),
            BoxedIo::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            BoxedIo::Plain(s) => Pin::new(s).poll_shutdown(cx),
            BoxedIo::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

pub(super) trait WireRead: Send {
    fn recv_value(
        &mut self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<Option<Value>>> + Send + '_>>;
}

pub(super) trait WireWrite: Send {
    fn send_value(
        &mut self,
        v: Value,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>>;
}

pub(super) struct NdjsonR<R> {
    reader: NdjsonReader<tokio::io::ReadHalf<R>>,
}
pub(super) struct NdjsonW<W> {
    pub(super) w: tokio::io::WriteHalf<W>,
}

impl<R: AsyncRead + Unpin> NdjsonR<R> {
    pub(super) fn new(r: tokio::io::ReadHalf<R>) -> Self {
        Self {
            reader: NdjsonReader::new(r),
        }
    }
}

impl<R: AsyncRead + Unpin + Send> WireRead for NdjsonR<R> {
    fn recv_value(
        &mut self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<Option<Value>>> + Send + '_>> {
        Box::pin(async move { self.reader.next_value().await })
    }
}

impl<W: AsyncWrite + Unpin + Send> WireWrite for NdjsonW<W> {
    fn send_value(
        &mut self,
        v: Value,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move { write_json_line(&mut self.w, &v).await })
    }
}

pub(super) type WsStream = tokio_tungstenite::WebSocketStream<BoxedIo>;
pub(super) type WsSplitR = futures::stream::SplitStream<WsStream>;
pub(super) type WsSplitW = futures::stream::SplitSink<WsStream, Message>;

pub(super) struct WsR {
    pub(super) r: WsSplitR,
}
pub(super) struct WsW {
    pub(super) w: WsSplitW,
}

impl WireRead for WsR {
    fn recv_value(
        &mut self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<Option<Value>>> + Send + '_>> {
        Box::pin(async move {
            while let Some(msg) = self.r.next().await {
                let m = msg?;
                match m {
                    Message::Text(t) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&t) {
                            return Ok(Some(v));
                        }
                    }
                    Message::Binary(b) => {
                        if let Ok(v) = serde_json::from_slice::<Value>(&b) {
                            return Ok(Some(v));
                        }
                    }
                    Message::Close(_) => return Ok(None),
                    Message::Ping(_) | Message::Pong(_) => continue,
                    _ => continue,
                }
            }
            Ok(None)
        })
    }
}

impl WireWrite for WsW {
    fn send_value(
        &mut self,
        v: Value,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            let s = serde_json::to_string(&v)?;
            self.w.send(Message::Text(s.into())).await?;
            Ok(())
        })
    }
}

pub(super) struct EventSubState {
    pub(super) last_seq: i64,
    /// While `Some(buf)`, initial DB catchup or lag recovery is running; the live
    /// forwarder buffers matching events here instead of advancing `last_seq` or
    /// sending out of order. Once catchup finishes and `buf` is drained, this
    /// becomes `None`.
    pub(super) pending: Option<Vec<(i64, Value)>>,
    /// True while a background catch-up or initial subscribe handoff task owns
    /// SQLite replay for this subscription.
    pub(super) catchup_running: bool,
    /// Set when a lag/overflow occurs while `catchup_running` is true so the
    /// active task performs another SQLite pass before returning to live mode.
    pub(super) needs_catchup: bool,
}

impl EventSubState {
    pub(super) fn new_buffering(after_seq: i64) -> Arc<StdMutex<Self>> {
        Arc::new(StdMutex::new(Self {
            last_seq: after_seq,
            pending: Some(Vec::new()),
            catchup_running: true,
            needs_catchup: false,
        }))
    }

    pub(super) fn new_inactive() -> Arc<StdMutex<Self>> {
        Arc::new(StdMutex::new(Self {
            last_seq: 0,
            pending: None,
            catchup_running: false,
            needs_catchup: false,
        }))
    }
}

pub(super) struct SubSpec {
    pub(super) channel: String,
    pub(super) kind: String, // "events" | "topic"
    pub(super) topic: String,
    pub(super) task_id: Option<String>,
    pub(super) ev_state: Arc<StdMutex<EventSubState>>,
    pub(super) include_gates: bool,
    pub(super) include_evidence: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};
    use tokio::io::ReadBuf;

    struct CountingStream {
        inner: Cursor<Vec<u8>>,
        reads: Arc<AtomicUsize>,
    }

    impl AsyncRead for CountingStream {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for CountingStream {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Ready(Ok(buf.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn ndjson_r_reads_512kib_frame_without_byte_by_byte_reads() {
        let pad_len = 512 * 1024 - 64;
        let payload = format!(
            "{{\"id\":1,\"method\":\"system.health\",\"params\":{{\"pad\":\"{}\"}}}}\n",
            "x".repeat(pad_len)
        );
        let reads = Arc::new(AtomicUsize::new(0));
        let stream = CountingStream {
            inner: Cursor::new(payload.into_bytes()),
            reads: reads.clone(),
        };
        let (r, _w) = tokio::io::split(stream);
        let mut ndjson_r = NdjsonR::new(r);

        let val = ndjson_r
            .recv_value()
            .await
            .unwrap()
            .expect("expected JSON-RPC frame");
        assert_eq!(val["method"], json!("system.health"));
        assert_eq!(
            val["params"]["pad"].as_str().map(|s| s.len()),
            Some(pad_len)
        );
        assert_eq!(ndjson_r.recv_value().await.unwrap(), None);

        let total_reads = reads.load(Ordering::SeqCst);
        assert!(
            total_reads <= 16,
            "expected <= 16 buffered read calls for 512 KiB frame via NdjsonR, got {total_reads}"
        );
    }
}
