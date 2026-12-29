use serde_json::{json, Value};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::process;

const MAX_FRAME_BYTES: u32 = 16 * 1024 * 1024;

fn read_frame<R: Read>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut header = [0u8; 4];
    let mut filled = 0;
    while filled < 4 {
        match reader.read(&mut header[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "mid-header EOF")),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    let n = u32::from_le_bytes(header);
    if n == 0 || n > MAX_FRAME_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("invalid frame size {n}")));
    }
    let mut buf = vec![0u8; n as usize];
    reader.read_exact(&mut buf)?;
    Ok(Some(buf))
}

fn write_frame<W: Write>(writer: &mut W, value: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    writer.write_all(&(bytes.len() as u32).to_le_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());

    loop {
        let payload = match read_frame(&mut reader) {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(e) => {
                eprintln!("log-digest-sidecar protocol error: {e}");
                process::exit(2);
            }
        };
        let req: Value = match serde_json::from_slice(&payload) {
            Ok(v) => v,
            Err(e) => {
                let _ = write_frame(&mut writer, &json!({ "id": null, "error": { "code": "PARSE_ERROR", "message": e.to_string() } }));
                continue;
            }
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(Value::Null);
        let resp = if method == "log.digestFile" || method == "log.digestText" || method == "handle" {
            let out = catch_unwind(AssertUnwindSafe(|| wb_log_digest::handle(&params)));
            match out {
                Ok(v) => json!({ "id": id, "result": v }),
                Err(_) => json!({ "id": id, "error": { "code": "PANIC", "message": "log-digest handler panic" } }),
            }
        } else if method == "log.normalize" {
            let text = params.get("source").and_then(Value::as_str).or_else(|| params.get("text").and_then(Value::as_str)).unwrap_or("");
            json!({ "id": id, "result": { "normalized": wb_log_digest::normalize_log_line_for_signature(text) } })
        } else if method == "ping" {
            json!({ "id": id, "result": { "pong": true } })
        } else {
            json!({ "id": id, "error": { "code": "METHOD_NOT_FOUND", "message": format!("unknown method {method}") } })
        };
        if write_frame(&mut writer, &resp).is_err() {
            break;
        }
    }
}
