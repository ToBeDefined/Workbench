use serde_json::{json, Value};
use std::path::PathBuf;
use wb_server::rpc_pipe::RpcPipe;

fn arg_val(args: &[String], f: &str) -> Option<String> {
    args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).cloned()
}

#[tokio::main]
async fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let socket = arg_val(&raw, "--socket")
        .or_else(|| std::env::var("WORKBENCH_CORE_SOCKET").ok())
        .or_else(|| std::env::var("WB_CORE_SOCKET").ok())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let h = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            PathBuf::from(h).join(".workbench/wb.sock")
        });

    // Subcommands start at first non-flag arg (respecting --socket value position)
    let mut positional = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let a = &raw[i];
        if a.starts_with("--") {
            // flags that take a value
            let takes_val = matches!(a.as_str(), "--socket" | "--goal" | "--cwd" | "--mode" | "--verify" | "--text" | "--task" | "--id" | "--choice" | "--digest" | "--rev" | "--title");
            if takes_val {
                if let Some(v) = raw.get(i + 1) {
                    if a == "--verify" || a == "--goal" || a == "--mode" {
                        positional.push(format!("{}={}", a.trim_start_matches("--"), v));
                    }
                    i += 2;
                    continue;
                }
            }
            i += 1;
            continue;
        }
        positional.push(a.clone());
        i += 1;
    }

    let cmd = positional.first().map(|s| s.as_str()).unwrap_or("help");
    let pipe = match RpcPipe::connect(&socket).await {
        Ok(p) => p,
        Err(e) => {
            println!("{}", json!({ "ok": false, "error": { "code": e.code, "message": e.message } }));
            std::process::exit(4);
        }
    };

    let req: Value = match cmd {
        "doctor" => json!({ "method": "doctor", "params": {} }),
        "overview" => json!({ "method": "workbench.overview", "params": { "limit": arg_val(&raw, "--limit").and_then(|s| s.parse::<i64>().ok()).unwrap_or(50) } }),
        "list" | "tasks" => json!({ "method": "task.list", "params": { "limit": 50, "status": arg_val(&raw, "--status") } }),
        "get" | "mission" => json!({ "method": "workbench.mission", "params": { "taskId": arg_val(&raw, "--task").or_else(|| positional.get(1).cloned()).unwrap_or_default() } }),
        "launch" => {
            let goal = arg_val(&raw, "--goal").unwrap_or_else(|| positional.iter().filter(|s| !s.contains('=')).skip(1).cloned().collect::<Vec<_>>().join(" "));
            let verifies: Vec<String> = raw.iter().enumerate().filter(|(_, a)| *a == "--verify").filter_map(|(i, _)| raw.get(i + 1).cloned()).collect();
            json!({ "method": "workbench.launch", "params": {
                "goal": goal, "mode": arg_val(&raw, "--mode").unwrap_or_else(|| "autonomy".into()),
                "cwd": arg_val(&raw, "--cwd"), "autoStart": !raw.iter().any(|a| a == "--no-start"),
                "verifyCommands": verifies, "autonomyProfile": arg_val(&raw, "--autonomy").unwrap_or_else(|| "A2".into()),
            } })
        }
        "steer" => json!({ "method": "prompt.submit", "params": {
            "taskId": arg_val(&raw, "--task"), "text": arg_val(&raw, "--text").unwrap_or_default(),
            "mode": arg_val(&raw, "--mode").unwrap_or_else(|| "auto".into()),
        } }),
        "cancel" => json!({ "method": "task.cancel", "params": { "taskId": arg_val(&raw, "--task").or_else(|| positional.get(1).cloned()) } }),
        "gates" | "gate" => {
            if positional.get(1).map(|s| s.as_str()) == Some("resolve") {
                json!({ "method": "gate.resolve", "params": {
                    "gateId": arg_val(&raw, "--id"), "choice": arg_val(&raw, "--choice").unwrap_or_else(|| "allow_once".into()),
                    "actionDigest": arg_val(&raw, "--digest"), "expectedRevision": arg_val(&raw, "--rev").and_then(|s| s.parse::<i64>().ok()),
                } })
            } else {
                json!({ "method": "gate.list", "params": { "status": arg_val(&raw, "--status") } })
            }
        }
        "pool" => {
            if positional.get(1).map(|s| s.as_str()) == Some("import") {
                let paths: Vec<String> = positional.iter().skip(2).filter(|s| !s.contains('=')).cloned().collect();
                json!({ "method": "pool.import", "params": { "paths": paths } })
            } else {
                json!({ "method": "pool.list", "params": {} })
            }
        }
        "devices" => json!({ "method": "device.list", "params": {} }),
        "diff" => json!({ "method": "repo.diff", "params": { "taskId": arg_val(&raw, "--task"), "cwd": arg_val(&raw, "--cwd") } }),
        "schemas" => {
            println!("{}", serde_json::to_string_pretty(&wb_server::types::export_json_schemas()).unwrap_or_default());
            return;
        }
        _ => {
            println!("{}", json!({ "commands": ["doctor","overview","list","get","launch","steer","cancel","gate","pool","devices","diff","schemas"] }));
            return;
        }
    };

    let method = req.get("method").and_then(Value::as_str).unwrap_or("").to_string();
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
    match pipe.request(&method, params, 120_000).await {
        Ok(v) => println!("{}", serde_json::to_string(&v).unwrap_or_default()),
        Err(e) => {
            println!("{}", json!({ "error": { "code": e.code, "message": e.message, "reasonCode": e.reason_code } }));
            std::process::exit(3);
        }
    }
}
