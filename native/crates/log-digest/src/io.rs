use crate::accumulator::{
    DigestLimits, LogDigestResult, digest_reader, digest_text, read_bounded_line,
};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Instant;

pub fn digest_file_streaming(
    path: &Path,
    max_bytes: Option<u64>,
    limits: DigestLimits,
) -> io::Result<LogDigestResult> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut skip_partial_first_line = false;
    if let Some(mb) = max_bytes
        && mb > 0
        && size > mb
    {
        file.seek(SeekFrom::Start(size - mb))?;
        skip_partial_first_line = true;
    }
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    if skip_partial_first_line {
        let mut discard = Vec::new();
        let _ = read_bounded_line(&mut reader, &mut discard, 65_536)?;
    }
    Ok(digest_reader(reader, limits))
}

pub fn handle(params: &Value) -> Value {
    let limits: DigestLimits = params
        .get("limits")
        .and_then(|v| serde_json::from_value::<DigestLimits>(v.clone()).ok())
        .unwrap_or_default();

    if let Some(text) = params.get("text").and_then(Value::as_str) {
        let r = digest_text(text, limits);
        return serde_json::to_value(r).unwrap_or_else(|e| json!({ "error": e.to_string() }));
    }

    if let Some(fp) = params
        .get("filePath")
        .and_then(Value::as_str)
        .or_else(|| params.get("file_path").and_then(Value::as_str))
    {
        let max_bytes = params
            .get("maxBytes")
            .and_then(Value::as_u64)
            .or_else(|| params.get("max_bytes").and_then(Value::as_u64));
        match digest_file_streaming(Path::new(fp), max_bytes, limits) {
            Ok(r) => serde_json::to_value(r).unwrap_or_else(|e| json!({ "error": e.to_string() })),
            Err(e) => json!({ "error": e.to_string(), "filePath": fp }),
        }
    } else {
        json!({ "error": "log-digest handle requires filePath or text parameter" })
    }
}

pub fn handle_with_timing(params: &Value) -> (Value, u128) {
    let t0 = Instant::now();
    let v = handle(params);
    (v, t0.elapsed().as_millis())
}

pub fn read_to_string_capped(path: &Path, max_bytes: u64) -> io::Result<String> {
    let f = File::open(path)?;
    let mut out = Vec::new();
    f.take(max_bytes).read_to_end(&mut out)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    #[test]
    fn handle_and_streaming_file_io_cover_text_file_tail_and_errors() {
        let missing = handle(&json!({}));
        assert!(missing.get("error").is_some());

        let text_out = handle(&json!({
            "text": "info: boot\nerror[E0425]: cannot find value `x`\n",
        }));
        assert!(text_out.get("error").is_none());
        assert!(text_out["totalLines"].as_u64().unwrap_or(0) >= 2);

        let tmp_path = std::env::temp_dir().join(format!(
            "workstation-log-digest-io-{}.log",
            std::process::id()
        ));
        {
            let mut f = File::create(&tmp_path).expect("create temp log");
            writeln!(f, "prefix line 1").unwrap();
            writeln!(f, "prefix line 2").unwrap();
            writeln!(f, "error: final failure marker").unwrap();
        }

        let (file_out, _ms) = handle_with_timing(&json!({
            "filePath": tmp_path.to_string_lossy(),
            "maxBytes": 40,
        }));
        assert!(file_out.get("error").is_none());

        let full_res = digest_file_streaming(&tmp_path, None, DigestLimits::default())
            .expect("full streaming digest");
        assert!(full_res.total_lines >= 3);

        let capped = read_to_string_capped(&tmp_path, 6).expect("capped read");
        assert_eq!(capped, "prefix");

        let _ = std::fs::remove_file(&tmp_path);

        let missing_file = handle(&json!({
            "file_path": tmp_path.to_string_lossy(),
        }));
        assert!(missing_file.get("error").is_some());
    }
}
