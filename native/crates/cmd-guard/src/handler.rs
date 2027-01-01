use crate::walker::analyze;
use serde_json::{Value, json};
use std::time::Instant;

pub fn handle(params: &Value) -> Value {
    let source = params
        .as_str()
        .map(|s| s.to_string())
        .or_else(|| {
            params
                .get("source")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
        })
        .or_else(|| {
            params
                .get("command")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
        })
        .or_else(|| {
            params
                .get("cmd")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
        })
        .unwrap_or_default();
    match serde_json::to_value(analyze(&source)) {
        Ok(v) => v,
        Err(e) => json!({ "parseOk": false, "error": e.to_string() }),
    }
}

pub fn handle_with_timing(params: &Value) -> (Value, u128) {
    let start = Instant::now();
    let out = handle(params);
    (out, start.elapsed().as_micros())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn handle_extracts_command_from_supported_param_shapes() {
        for params in [
            json!("git status"),
            json!({ "source": "git status" }),
            json!({ "command": "git status" }),
            json!({ "cmd": "git status" }),
        ] {
            let out = handle(&params);
            assert_eq!(out["parseOk"], json!(true));
            assert_eq!(out["invocations"][0]["program"], json!("git"));
        }

        let empty = handle(&json!({}));
        assert_eq!(empty["parseOk"], json!(false));
        assert_eq!(empty["invocations"], json!([]));

        let (timed_out, _elapsed_us) = handle_with_timing(&json!({ "command": "rm -rf /tmp/x" }));
        assert_eq!(timed_out["parseOk"], json!(true));
        assert_eq!(timed_out["invocations"][0]["program"], json!("rm"));
    }
}
