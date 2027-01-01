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
