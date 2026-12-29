mod dispatch;

use serde_json::{json, Map, Value};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::process;
use std::time::Instant;

pub const MAX_FRAME_BYTES: u32 = dispatch::MAX_FRAME_BYTES;

fn read_exact_or_eof<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) if filled == 0 => return Ok(false),
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "unexpected EOF mid-frame",
                ))
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

pub fn read_frame<R: Read>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut header = [0u8; 4];
    if !read_exact_or_eof(reader, &mut header)? {
        return Ok(None);
    }
    let len = u32::from_le_bytes(header);
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid frame length {len} (max {MAX_FRAME_BYTES})"),
        ));
    }
    let mut payload = vec![0u8; len as usize];
    reader.read_exact(&mut payload)?;
    Ok(Some(payload))
}

pub fn write_frame<W: Write>(writer: &mut W, value: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.is_empty() || bytes.len() > MAX_FRAME_BYTES as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("response frame length {} invalid", bytes.len()),
        ));
    }
    writer.write_all(&(bytes.len() as u32).to_le_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

fn envelope_with_timing(id: Value, outcome: Result<Value, (String, String)>, start: Instant) -> Value {
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    let mut map = Map::new();
    map.insert("id".to_string(), id);
    match outcome {
        Ok(v) => {
            map.insert("result".to_string(), v);
        }
        Err((code, message)) => {
            map.insert("error".to_string(), json!({ "code": code, "message": message }));
        }
    }
    map.insert("_engine".to_string(), json!("rust"));
    map.insert("durationMs".to_string(), json!(ms));
    map.insert("_durationMs".to_string(), json!(ms));
    Value::Object(map)
}

pub fn handle_request_value(req: &Value) -> Value {
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let start = Instant::now();
    if req.get("cancel").and_then(Value::as_bool) == Some(true) {
        return envelope_with_timing(id, Ok(json!({ "cancelled": true })), start);
    }
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    let outcome = catch_unwind(AssertUnwindSafe(|| dispatch::dispatch(method, &params)));
    match outcome {
        Ok(res) => envelope_with_timing(id, res, start),
        Err(payload) => {
            let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.clone()
            } else {
                "panic with non-string payload".to_string()
            };
            envelope_with_timing(id, Err(("PANIC".to_string(), msg)), start)
        }
    }
}

pub fn run_loop<R: Read, W: Write>(reader: &mut R, writer: &mut W) -> io::Result<()> {
    loop {
        let payload = match read_frame(reader)? {
            Some(p) => p,
            None => return Ok(()),
        };
        let req: Value = match serde_json::from_slice(&payload) {
            Ok(v) => v,
            Err(e) => {
                let resp = json!({
                    "id": null,
                    "error": { "code": "PARSE_ERROR", "message": format!("invalid UTF-8 JSON frame: {e}") },
                    "_engine": "rust",
                    "durationMs": 0.0,
                });
                write_frame(writer, &resp)?;
                continue;
            }
        };
        let resp = handle_request_value(&req);
        write_frame(writer, &resp)?;
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    if let Err(e) = run_loop(&mut reader, &mut writer) {
        eprintln!("wb-native-worker protocol I/O error (closing process): {e}");
        process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn concat_frames(msgs: &[Value]) -> Vec<u8> {
        let mut out = Vec::new();
        for m in msgs {
            write_frame(&mut out, m).unwrap();
        }
        out
    }

    fn decode_all(buf: &[u8]) -> Vec<Value> {
        let mut cur = Cursor::new(buf.to_vec());
        let mut out = Vec::new();
        while let Some(p) = read_frame(&mut cur).unwrap() {
            out.push(serde_json::from_slice(&p).unwrap());
        }
        out
    }

    #[test]
    fn panic_is_caught_per_request_and_process_loop_continues() {
        let input = concat_frames(&[
            json!({ "id": 1, "method": "ping", "params": {} }),
            json!({ "id": 2, "method": "panic_test", "params": {} }),
            json!({ "id": 3, "method": "version", "params": {} }),
            json!({ "id": 4, "method": "unknown_method", "params": {} }),
        ]);
        let mut reader = Cursor::new(input);
        let mut writer: Vec<u8> = Vec::new();
        run_loop(&mut reader, &mut writer).expect("loop must not abort on panic");

        let frames = decode_all(&writer);
        assert_eq!(frames.len(), 4);
        assert_eq!(frames[0]["result"]["pong"], true);
        assert_eq!(frames[0]["_engine"], "rust");
        assert_eq!(frames[1]["error"]["code"], "PANIC");
        assert_eq!(frames[2]["result"]["name"], "wb-native-worker");
        assert_eq!(frames[3]["error"]["code"], "METHOD_NOT_FOUND");
    }

    struct ChunkedReader {
        data: Vec<u8>,
        pos: usize,
        step: usize,
    }

    impl Read for ChunkedReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.pos >= self.data.len() {
                return Ok(0);
            }
            let n = self.step.min(buf.len()).min(self.data.len() - self.pos);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    #[test]
    fn u32le_framing_handles_tiny_partial_reads_and_coalesced_frames() {
        let input = concat_frames(&[
            json!({ "id": "a", "method": "ping" }),
            json!({ "id": "b", "method": "ping" }),
        ]);
        let mut cr = ChunkedReader { data: input, pos: 0, step: 2 };
        let f1 = read_frame(&mut cr).unwrap().unwrap();
        let v1: Value = serde_json::from_slice(&f1).unwrap();
        assert_eq!(v1["id"], "a");
        let f2 = read_frame(&mut cr).unwrap().unwrap();
        let v2: Value = serde_json::from_slice(&f2).unwrap();
        assert_eq!(v2["id"], "b");
        assert!(read_frame(&mut cr).unwrap().is_none());
    }

    #[test]
    fn oversized_frame_length_is_rejected_as_protocol_error() {
        let mut header = Vec::new();
        header.extend_from_slice(&(MAX_FRAME_BYTES + 1).to_le_bytes());
        let mut cur = Cursor::new(header);
        let err = read_frame(&mut cur).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        let zero = vec![0u8, 0, 0, 0];
        let mut zcur = Cursor::new(zero);
        assert!(read_frame(&mut zcur).is_err());
    }

    #[test]
    fn cancel_message_returns_structured_result() {
        let v = handle_request_value(&json!({ "id": "c1", "cancel": true }));
        assert_eq!(v["result"]["cancelled"], true);
    }

    #[test]
    fn worker_dispatch_returns_engine_and_timing_on_real_library_methods() {
        let resp = handle_request_value(&json!({ "id": "w1", "method": "cmd.analyze", "params": { "source": "echo hello" } }));
        assert_eq!(resp["_engine"], "rust");
        assert!(resp["durationMs"].is_number());
        assert_eq!(resp["result"]["parseOk"], true);
        assert_eq!(resp["result"]["invocations"][0]["program"], "echo");
    }
}
