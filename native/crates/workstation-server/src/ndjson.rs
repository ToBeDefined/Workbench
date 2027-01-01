use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

pub const DEFAULT_MAX_LINE: usize = 32 * 1024 * 1024;
const READ_BUF_CAPACITY: usize = 64 * 1024;

pub struct NdjsonReader<R> {
    reader: BufReader<R>,
    max_line: usize,
    buf: Vec<u8>,
}

impl<R: AsyncRead + Unpin> NdjsonReader<R> {
    pub fn new(reader: R) -> Self {
        Self::with_limit(reader, DEFAULT_MAX_LINE)
    }
    pub(crate) fn with_limit(reader: R, max_line: usize) -> Self {
        Self {
            reader: BufReader::with_capacity(READ_BUF_CAPACITY, reader),
            max_line,
            buf: Vec::with_capacity(max_line.min(16 * 1024)),
        }
    }

    pub(crate) async fn next_value(&mut self) -> anyhow::Result<Option<Value>> {
        loop {
            self.buf.clear();
            loop {
                let available = self.reader.fill_buf().await?;
                if available.is_empty() {
                    if self.buf.is_empty() {
                        return Ok(None);
                    }
                    break;
                }
                if let Some(pos) = available.iter().position(|&b| b == b'\n') {
                    if self.buf.len().saturating_add(pos) > self.max_line {
                        return Err(anyhow::anyhow!(
                            "ndjson line exceeds {} bytes",
                            self.max_line
                        ));
                    }
                    self.buf.extend_from_slice(&available[..pos]);
                    self.reader.consume(pos + 1);
                    break;
                }
                let chunk_len = available.len();
                if self.buf.len().saturating_add(chunk_len) > self.max_line {
                    return Err(anyhow::anyhow!(
                        "ndjson line exceeds {} bytes",
                        self.max_line
                    ));
                }
                self.buf.extend_from_slice(available);
                self.reader.consume(chunk_len);
            }
            if self.buf.last() == Some(&b'\r') {
                self.buf.pop();
            }
            if self.buf.iter().all(|b| b.is_ascii_whitespace()) {
                continue;
            }
            let v: Value = serde_json::from_slice(&self.buf).map_err(|e| {
                anyhow::anyhow!("invalid JSON line ({} bytes): {}", self.buf.len(), e)
            })?;
            return Ok(Some(v));
        }
    }
}

pub(crate) async fn write_json_line<W>(writer: &mut W, value: &Value) -> anyhow::Result<()>
where
    W: AsyncWrite + Unpin,
{
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

pub fn response_err_rpc(id: &Value, e: &crate::types::RpcError) -> Value {
    json!({ "id": id, "error": e.to_value() })
}

pub(crate) fn response_ok(id: &Value, result: Value) -> Value {
    json!({ "id": id, "result": result })
}

pub(crate) fn response_err(
    id: &Value,
    code: &str,
    message: &str,
    reason: Option<&str>,
    retryable: bool,
) -> Value {
    json!({
        "id": id,
        "error": { "code": code, "domainCode": code, "message": message, "reasonCode": reason, "retryable": retryable }
    })
}

pub(crate) fn notification(channel: &str, data: Value) -> Value {
    json!({ "type": "push", "channel": channel, "data": data })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};
    use tokio::io::ReadBuf;

    struct CountingReader<R> {
        inner: R,
        reads: Arc<AtomicUsize>,
    }

    impl<R: AsyncRead + Unpin> AsyncRead for CountingReader<R> {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }

    #[tokio::test]
    async fn reads_multi_line_stream() {
        let input = b"{\"id\":1,\"ok\":true}\n{\"id\":2,\"msg\":\"hello\"}\n{\"id\":3}\n";
        let mut reader = NdjsonReader::new(Cursor::new(input.as_slice()));

        assert_eq!(
            reader.next_value().await.unwrap(),
            Some(json!({"id": 1, "ok": true}))
        );
        assert_eq!(
            reader.next_value().await.unwrap(),
            Some(json!({"id": 2, "msg": "hello"}))
        );
        assert_eq!(reader.next_value().await.unwrap(), Some(json!({"id": 3})));
        assert_eq!(reader.next_value().await.unwrap(), None);
    }

    #[tokio::test]
    async fn handles_crlf_line_endings() {
        let input = b"{\"a\":1}\r\n{\"b\":\"two\"}\r\n";
        let mut reader = NdjsonReader::new(Cursor::new(input.as_slice()));

        assert_eq!(reader.next_value().await.unwrap(), Some(json!({"a": 1})));
        assert_eq!(
            reader.next_value().await.unwrap(),
            Some(json!({"b": "two"}))
        );
        assert_eq!(reader.next_value().await.unwrap(), None);
    }

    #[tokio::test]
    async fn skips_whitespace_only_lines() {
        let input = b"\n   \n\t \r\n{\"k\":\"v\"}\n  \t  \r\n   ";
        let mut reader = NdjsonReader::new(Cursor::new(input.as_slice()));

        assert_eq!(reader.next_value().await.unwrap(), Some(json!({"k": "v"})));
        assert_eq!(reader.next_value().await.unwrap(), None);
    }

    #[tokio::test]
    async fn parses_trailing_frame_at_eof_without_newline() {
        let input = b"{\"first\":1}\n{\"last\":2}";
        let mut reader = NdjsonReader::new(Cursor::new(input.as_slice()));

        assert_eq!(
            reader.next_value().await.unwrap(),
            Some(json!({"first": 1}))
        );
        assert_eq!(reader.next_value().await.unwrap(), Some(json!({"last": 2})));
        assert_eq!(reader.next_value().await.unwrap(), None);
    }

    #[tokio::test]
    async fn accepts_exact_max_line_and_rejects_max_line_plus_one() {
        let frame = r#"{"a":"123456"}"#; // 14 bytes
        let max_line = frame.len();

        // Exact max_line with newline
        let mut with_nl = frame.as_bytes().to_vec();
        with_nl.push(b'\n');
        let mut reader = NdjsonReader::with_limit(Cursor::new(with_nl), max_line);
        assert_eq!(
            reader.next_value().await.unwrap(),
            Some(json!({"a": "123456"}))
        );
        assert_eq!(reader.next_value().await.unwrap(), None);

        // Exact max_line at EOF without newline
        let mut reader_eof = NdjsonReader::with_limit(Cursor::new(frame.as_bytes()), max_line);
        assert_eq!(
            reader_eof.next_value().await.unwrap(),
            Some(json!({"a": "123456"}))
        );
        assert_eq!(reader_eof.next_value().await.unwrap(), None);

        // max_line + 1 with newline must fail without growing buf past max_line
        let oversized = b"{\"a\":\"1234567\"}\n"; // 15 bytes before '\n'
        let mut reader_over = NdjsonReader::with_limit(Cursor::new(oversized.as_slice()), max_line);
        let err = reader_over.next_value().await.unwrap_err();
        assert!(
            err.to_string().contains("exceeds"),
            "unexpected error: {err}"
        );
        assert!(reader_over.buf.len() <= max_line);

        // Unterminated oversized stream spanning multiple 64 KiB buffer fills
        let limit = 100 * 1024;
        let unterminated = vec![b'a'; limit + 64 * 1024];
        let mut reader_unterm = NdjsonReader::with_limit(Cursor::new(unterminated), limit);
        let err = reader_unterm.next_value().await.unwrap_err();
        assert!(
            err.to_string().contains("exceeds"),
            "unexpected error: {err}"
        );
        assert!(reader_unterm.buf.len() <= limit);
    }

    #[tokio::test]
    async fn reads_512kib_frame_in_buffered_chunks() {
        let pad_len = 512 * 1024 - 32;
        let pad = "x".repeat(pad_len);
        let payload = format!("{{\"id\":1,\"pad\":\"{}\"}}\n", pad);
        assert!(payload.len() >= 512 * 1024 - 32);

        let reads = Arc::new(AtomicUsize::new(0));
        let counting = CountingReader {
            inner: Cursor::new(payload.into_bytes()),
            reads: reads.clone(),
        };
        let mut reader = NdjsonReader::new(counting);
        let val = reader
            .next_value()
            .await
            .unwrap()
            .expect("expected 512 KiB frame");
        assert_eq!(val["id"], json!(1));
        assert_eq!(val["pad"].as_str().map(|s| s.len()), Some(pad_len));

        // 512 KiB with a 64 KiB BufReader takes ~9 read calls (vs 524,288 byte-by-byte or ~65 with 8 KiB)
        let total_reads = reads.load(Ordering::SeqCst);
        assert!(
            total_reads <= 16,
            "expected <= 16 buffered read calls for 512 KiB frame, got {total_reads}"
        );
    }

    #[tokio::test]
    async fn reader_handles_lf_crlf_whitespace_and_eof() {
        let input = b"  \n\r\n{\"a\":1}\n  \t \r\n{\"b\":\"two\"}\r\n{\"c\":true}";
        let mut reader = NdjsonReader::new(Cursor::new(&input[..]));

        assert_eq!(reader.next_value().await.unwrap(), Some(json!({ "a": 1 })));
        assert_eq!(
            reader.next_value().await.unwrap(),
            Some(json!({ "b": "two" }))
        );
        assert_eq!(
            reader.next_value().await.unwrap(),
            Some(json!({ "c": true }))
        );
        assert_eq!(reader.next_value().await.unwrap(), None);
    }

    #[tokio::test]
    async fn reader_returns_none_on_empty_or_whitespace_only_stream() {
        let mut empty = NdjsonReader::new(Cursor::new(&b""[..]));
        assert_eq!(empty.next_value().await.unwrap(), None);

        let mut spaces = NdjsonReader::new(Cursor::new(&b" \t\r\n\n   "[..]));
        assert_eq!(spaces.next_value().await.unwrap(), None);
    }

    #[tokio::test]
    async fn reader_rejects_oversized_line() {
        let input = b"{\"payload\":\"1234567890\"}\n";
        let mut reader = NdjsonReader::with_limit(Cursor::new(&input[..]), 10);

        let err = reader.next_value().await.unwrap_err();
        assert!(
            err.to_string().contains("ndjson line exceeds 10 bytes"),
            "unexpected error: {}",
            err
        );
    }

    #[tokio::test]
    async fn reader_rejects_invalid_json() {
        let input = b"{not valid json}\n";
        let mut reader = NdjsonReader::new(Cursor::new(&input[..]));

        let err = reader.next_value().await.unwrap_err();
        assert!(
            err.to_string().contains("invalid JSON line"),
            "unexpected error: {}",
            err
        );
    }

    #[tokio::test]
    async fn write_json_line_formats_and_round_trips() {
        let values = vec![
            json!({ "id": "1", "method": "ping", "params": {} }),
            json!({ "id": "2", "result": [1, 2, 3], "nested": { "ok": true } }),
        ];

        let mut buf = Vec::new();
        for v in &values {
            write_json_line(&mut buf, v).await.unwrap();
        }

        assert!(buf.ends_with(b"\n"));
        let lines: Vec<&[u8]> = buf
            .split(|b| *b == b'\n')
            .filter(|s| !s.is_empty())
            .collect();
        assert_eq!(lines.len(), values.len());

        let mut reader = NdjsonReader::new(Cursor::new(buf));
        for expected in &values {
            assert_eq!(reader.next_value().await.unwrap(), Some(expected.clone()));
        }
        assert_eq!(reader.next_value().await.unwrap(), None);
    }
}
