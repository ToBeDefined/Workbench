//! Desktop inspector mobile verification step text codec.

use serde_json::{Value, json};

fn parse_mobile_steps_text(text: &str) -> Vec<Value> {
    let mut steps = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('{') {
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                steps.push(v);
            }
            continue;
        }
        if let Some((verb, arg)) = line.split_once(':') {
            let verb = verb.trim();
            let arg = arg.trim();
            match verb {
                "assert_text" | "断言" | "断言文本" => {
                    steps.push(json!({"action": "assert_text", "text": arg, "timeoutMs": 8000}))
                }
                "assert_not_text" => steps.push(json!({"action": "assert_not_text", "text": arg})),
                "tap_text" | "点击" | "点按" => {
                    steps.push(json!({"action": "tap_text", "text": arg}))
                }
                "type_text" | "输入" => steps.push(json!({"action": "type_text", "text": arg})),
                "screenshot" | "截图" => {
                    steps.push(json!({"action": "screenshot", "label": arg}))
                }
                "wait" | "等待" => {
                    steps.push(json!({"action": "wait", "ms": arg.parse::<u64>().unwrap_or(1000)}))
                }
                _ => {}
            }
        }
    }
    steps
}

pub fn mobile_steps_to_text(mobile: &Option<Value>) -> String {
    let mut lines = Vec::new();
    if let Some(arr) = mobile
        .as_ref()
        .and_then(|m| m.get("steps"))
        .and_then(Value::as_array)
    {
        for s in arr {
            let action = s.get("action").and_then(Value::as_str).unwrap_or("");
            let text = s.get("text").and_then(Value::as_str).unwrap_or("");
            let label = s.get("label").and_then(Value::as_str).unwrap_or("");
            match action {
                "assert_text"
                    if !text.is_empty()
                        && s.get("timeoutMs").and_then(Value::as_u64).unwrap_or(8000) == 8000 =>
                {
                    lines.push(format!("assert_text: {}", text));
                }
                "assert_not_text" if !text.is_empty() => {
                    lines.push(format!("assert_not_text: {}", text))
                }
                "tap_text" if !text.is_empty() => lines.push(format!("tap_text: {}", text)),
                "type_text" if !text.is_empty() => lines.push(format!("type_text: {}", text)),
                "screenshot" => lines.push(format!("screenshot: {}", label)),
                "wait" => lines.push(format!(
                    "wait: {}",
                    s.get("ms").and_then(Value::as_u64).unwrap_or(1000)
                )),
                _ => lines.push(s.to_string()),
            }
        }
    }
    lines.join("\n")
}

pub fn mobile_str(mobile: &Option<Value>, key: &str) -> String {
    mobile
        .as_ref()
        .and_then(|m| m.get(key))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

pub fn mobile_with_str(mobile: &Option<Value>, key: &str, value: &str) -> Value {
    let mut map = mobile
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(|| {
            let mut m = serde_json::Map::new();
            m.insert("platform".into(), json!("ios"));
            m
        });
    let v = value.trim();
    if v.is_empty() {
        map.remove(key);
    } else {
        map.insert(key.to_string(), json!(v));
    }
    Value::Object(map)
}

pub fn mobile_with_steps(mobile: &Option<Value>, steps: Vec<Value>) -> Value {
    let mut map = mobile
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_else(|| {
            let mut m = serde_json::Map::new();
            m.insert("platform".into(), json!("ios"));
            m
        });
    map.insert("steps".into(), Value::Array(steps));
    Value::Object(map)
}

pub fn mobile_steps_from_text(text: &str) -> Vec<Value> {
    parse_mobile_steps_text(text)
}
