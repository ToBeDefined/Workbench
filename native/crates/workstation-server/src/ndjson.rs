use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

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
                    return Err(anyhow::anyhow!(
                        "ndjson line exceeds {} bytes",
                        self.max_line
                    ));
                }
                self.buf.push(byte[0]);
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

pub fn response_err(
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

pub fn notification(channel: &str, data: Value) -> Value {
    json!({ "type": "push", "channel": channel, "data": data })
}
