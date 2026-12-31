use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use serde_json::{Value, json};

pub const DEFAULT_MAX_LINE: usize = 32 * 1024 * 1024;

pub struct NdjsonReader<R> {
    reader: BufReader<R>,
    max_line: usize,
    buf: Vec<u8>,
}

impl<R: AsyncRead + Unpin> NdjsonReader<R> {
    pub fn new(reader: R) -> Self {
        Self::with_limit(reader, DEFAULT_MAX_LINE)
    }
    pub fn with_limit(reader: R, max_line: usize) -> Self {
        Self {
            reader: BufReader::new(reader),
            max_line,
            buf: Vec::with_capacity(16 * 1024),
        }
    }

    pub async fn next_value(&mut self) -> anyhow::Result<Option<Value>> {
        loop {
            self.buf.clear();
            let mut byte = [0u8; 1];
            loop {
                let n = self.reader.read(&mut byte).await?;
                if n == 0 {
                    if self.buf.is_empty() {
                        return Ok(None);
                    }
                    break;
                }
                if byte[0] == b'\n' {
                    break;
                }
                if self.buf.len() >= self.max_line {
                    return Err(anyhow::anyhow!("ndjson line exceeds {} bytes", self.max_line));
                }
                self.buf.push(byte[0]);
            }
            if self.buf.last() == Some(&b'\r') {
                self.buf.pop();
            }
            if self.buf.iter().all(|b| b.is_ascii_whitespace()) {
                continue;
            }
            let v: Value = serde_json::from_slice(&self.buf)
                .map_err(|e| anyhow::anyhow!("invalid JSON line ({} bytes): {}", self.buf.len(), e))?;
            return Ok(Some(v));
        }
    }
}

pub async fn write_json_line<W>(writer: &mut W, value: &Value) -> anyhow::Result<()>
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

pub fn response_ok(id: &Value, result: Value) -> Value {
    json!({ "id": id, "result": result })
}

pub fn response_err(id: &Value, code: &str, message: &str, reason: Option<&str>, retryable: bool) -> Value {
    json!({
        "id": id,
        "error": { "code": code, "domainCode": code, "message": message, "reasonCode": reason, "retryable": retryable }
    })
}

pub fn notification(channel: &str, data: Value) -> Value {
    json!({ "type": "push", "channel": channel, "data": data })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[tokio::test]
    async fn reader_handles_lf_crlf_whitespace_and_eof() {
        let input = b"  \n\r\n{\"a\":1}\n  \t \r\n{\"b\":\"two\"}\r\n{\"c\":true}";
        let mut reader = NdjsonReader::new(Cursor::new(&input[..]));

        assert_eq!(reader.next_value().await.unwrap(), Some(json!({ "a": 1 })));
        assert_eq!(reader.next_value().await.unwrap(), Some(json!({ "b": "two" })));
        assert_eq!(reader.next_value().await.unwrap(), Some(json!({ "c": true })));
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
        let lines: Vec<&[u8]> = buf.split(|b| *b == b'\n').filter(|s| !s.is_empty()).collect();
        assert_eq!(lines.len(), values.len());

        let mut reader = NdjsonReader::new(Cursor::new(buf));
        for expected in &values {
            assert_eq!(reader.next_value().await.unwrap(), Some(expected.clone()));
        }
        assert_eq!(reader.next_value().await.unwrap(), None);
    }
}

