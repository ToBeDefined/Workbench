use serde_json::{Value, json};
use std::path::PathBuf;
use workstation_server::rpc_pipe::RpcPipe;

fn arg_val(args: &[String], f: &str) -> Option<String> {
    args.iter()
        .position(|a| a == f)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

#[tokio::main]
async fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let socket = arg_val(&raw, "--socket")
        .or_else(|| std::env::var("WORKSTATION_CORE_SOCKET").ok())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let h = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            PathBuf::from(h).join(".workstation/workstation.sock")
        });

    // Subcommands start at first non-flag arg (respecting value-taking flags so flag values never leak into positional goal)
    let mut positional = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let a = &raw[i];
        if a.starts_with("--") {
            let takes_val = matches!(
                a.as_str(),
                "--socket"
                    | "--goal"
                    | "--cwd"
                    | "--mode"
                    | "--verify"
                    | "--text"
                    | "--task"
                    | "--id"
                    | "--choice"
                    | "--digest"
                    | "--rev"
                    | "--title"
                    | "--autonomy"
                    | "--isolation"
                    | "--driver"
                    | "--driver-command"
                    | "--budget"
                    | "--max-attempts"
                    | "--workflow-spec"
                    | "--protected"
                    | "--limit"
                    | "--status"
                    | "--note"
                    | "--node"
                    | "--kind"
                    | "--command"
                    | "--after"
                    | "--before"
                    | "--deps"
                    | "--rewire"
                    | "--max"
                    | "--ver"
                    | "--idem"
                    | "--reason"
                    | "--category"
                    | "--query"
                    | "--file"
                    | "--version"
                    | "--tpl"
            );
            if takes_val && raw.get(i + 1).is_some() {
                i += 2;
                continue;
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
            println!(
                "{}",
                json!({ "ok": false, "error": { "code": e.code, "message": e.message } })
            );
            std::process::exit(4);
        }
    };

    let req: Value = match cmd {
        "doctor" => json!({ "method": "doctor", "params": {} }),
        "overview" => {
            json!({ "method": "workstation.overview", "params": { "limit": arg_val(&raw, "--limit").and_then(|s| s.parse::<i64>().ok()).unwrap_or(50) } })
        }
        "list" | "tasks" => {
            json!({ "method": "task.list", "params": { "limit": 50, "status": arg_val(&raw, "--status") } })
        }
        "get" | "mission" => {
            json!({ "method": "workstation.mission", "params": { "taskId": arg_val(&raw, "--task").or_else(|| positional.get(1).cloned()).unwrap_or_default() } })
        }
        "launch" => {
            let goal = arg_val(&raw, "--goal").unwrap_or_else(|| {
                positional
                    .iter()
                    .skip(1)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ")
            });
            let verifies: Vec<String> = raw
                .iter()
                .enumerate()
                .filter(|(_, a)| *a == "--verify")
                .filter_map(|(i, _)| raw.get(i + 1).cloned())
                .collect();
            let protected: Vec<String> = raw
                .iter()
                .enumerate()
                .filter(|(_, a)| *a == "--protected")
                .filter_map(|(i, _)| raw.get(i + 1))
                .flat_map(|s| s.split(','))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let wf_spec = arg_val(&raw, "--workflow-spec").map(|v| {
                let txt = if v.trim_start().starts_with('{') {
                    v
                } else {
                    std::fs::read_to_string(&v).unwrap_or_else(|e| {
                        eprintln!("cannot read --workflow-spec {}: {}", v, e);
                        std::process::exit(2);
                    })
                };
                serde_json::from_str::<Value>(&txt).unwrap_or_else(|e| {
                    eprintln!("invalid workflowSpec JSON: {}", e);
                    std::process::exit(2);
                })
            });
            json!({ "method": "workstation.launch", "params": {
                "goal": goal, "mode": arg_val(&raw, "--mode").unwrap_or_else(|| "autonomy".into()),
                "cwd": arg_val(&raw, "--cwd"), "autoStart": !raw.iter().any(|a| a == "--no-start"),
                "verifyCommands": verifies, "autonomyProfile": arg_val(&raw, "--autonomy").unwrap_or_else(|| "A2".into()),
                "isolationMode": arg_val(&raw, "--isolation"), "driverKind": arg_val(&raw, "--driver"),
                "driverCommand": arg_val(&raw, "--driver-command"),
                "budgetUsd": arg_val(&raw, "--budget").and_then(|s| s.parse::<f64>().ok()),
                "maxAttempts": arg_val(&raw, "--max-attempts").and_then(|s| s.parse::<i64>().ok()),
                "protectedPaths": protected, "title": arg_val(&raw, "--title"),
                "workflowSpec": wf_spec, "templateId": arg_val(&raw, "--tpl"),
                "templateVersion": arg_val(&raw, "--version").and_then(|s| s.parse::<i64>().ok()),
            } })
        }
        "workflow" => {
            let sub = positional.get(1).map(|s| s.as_str()).unwrap_or("show");
            let tid = arg_val(&raw, "--task")
                .or_else(|| positional.get(2).filter(|_| sub == "show").cloned());
            let mut ops: Vec<Value> = Vec::new();
            match sub {
                "show" => json!({ "method": "workflow.getGraph", "params": { "taskId": tid } }),
                "add" | "remove" | "retry" | "parallel" => {
                    match sub {
                        "add" => {
                            let deps: Vec<String> = arg_val(&raw, "--deps").map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
                            let after: Vec<String> = arg_val(&raw, "--after").map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
                            let before: Vec<String> = arg_val(&raw, "--before").map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
                            ops.push(json!({ "op": "addNode", "node": {
                                "id": arg_val(&raw, "--node").unwrap_or_default(),
                                "title": arg_val(&raw, "--title").unwrap_or_else(|| arg_val(&raw, "--node").unwrap_or_else(|| "新节点".into())),
                                "kind": arg_val(&raw, "--kind").unwrap_or_else(|| "command".into()),
                                "goal": arg_val(&raw, "--goal"), "command": arg_val(&raw, "--command"),
                                "verifyCommands": [], "dependsOn": deps,
                            }, "insertAfter": after, "before": before }));
                        }
                        "remove" => ops.push(json!({ "op": "removeNode", "nodeId": arg_val(&raw, "--node").or(arg_val(&raw, "--id")), "rewire": arg_val(&raw, "--rewire").unwrap_or_else(|| "bypass".into()), "force": raw.iter().any(|a| a == "--force") })),
                        "retry" => ops.push(json!({ "op": "retryNode", "nodeId": arg_val(&raw, "--node").or(arg_val(&raw, "--id")), "includeDownstream": raw.iter().any(|a| a == "--downstream") })),
                        _ => ops.push(json!({ "op": "setMaxParallel", "maxParallel": arg_val(&raw, "--max").and_then(|s| s.parse::<usize>().ok()).unwrap_or(3) })),
                    }
                    json!({ "method": "workflow.mutate", "params": {
                        "taskId": tid, "ops": ops, "expectedGraphVersion": arg_val(&raw, "--ver").and_then(|s| s.parse::<i64>().ok()),
                        "idempotencyKey": arg_val(&raw, "--idem"), "reason": arg_val(&raw, "--reason").unwrap_or_else(|| format!("workstation workflow {}", sub)), "actor": "workstation-cli",
                    } })
                }
                "templates" => {
                    json!({ "method": "workflow.listTemplates", "params": {
                        "category": arg_val(&raw, "--category"), "query": arg_val(&raw, "--query"),
                        "limit": arg_val(&raw, "--limit").and_then(|s| s.parse::<i64>().ok()).unwrap_or(50),
                    } })
                }
                "template-get" => {
                    let id = arg_val(&raw, "--id")
                        .or(arg_val(&raw, "--tpl"))
                        .or_else(|| positional.get(2).cloned())
                        .unwrap_or_default();
                    json!({ "method": "workflow.getTemplate", "params": { "id": id } })
                }
                "template-create" | "template-publish" => {
                    let f = arg_val(&raw, "--file")
                        .or(arg_val(&raw, "--workflow-spec"))
                        .unwrap_or_else(|| {
                            eprintln!("--file SPEC.json required");
                            std::process::exit(2);
                        });
                    let txt = if f.trim_start().starts_with('{') {
                        f
                    } else {
                        std::fs::read_to_string(&f).unwrap_or_else(|e| {
                            eprintln!("cannot read {}: {}", f, e);
                            std::process::exit(2);
                        })
                    };
                    let spec: Value = serde_json::from_str(&txt).unwrap_or_else(|e| {
                        eprintln!("invalid spec JSON: {}", e);
                        std::process::exit(2);
                    });
                    if sub == "template-create" {
                        json!({ "method": "workflow.createTemplate", "params": {
                            "id": arg_val(&raw, "--id").or(arg_val(&raw, "--tpl")), "name": arg_val(&raw, "--name").or(arg_val(&raw, "--title")).unwrap_or_else(|| "自定义工作流模板".into()),
                            "category": arg_val(&raw, "--category"), "note": arg_val(&raw, "--note"), "spec": spec, "publish": true,
                        } })
                    } else {
                        json!({ "method": "workflow.publishTemplate", "params": {
                            "id": arg_val(&raw, "--id").or(arg_val(&raw, "--tpl")).unwrap_or_default(),
                            "note": arg_val(&raw, "--note"), "spec": spec,
                            "expectedHeadVersion": arg_val(&raw, "--ver").and_then(|s| s.parse::<i64>().ok()),
                        } })
                    }
                }
                "apply" => {
                    let f = arg_val(&raw, "--file")
                        .or(arg_val(&raw, "--workflow-spec"))
                        .unwrap_or_else(|| {
                            eprintln!("--file SPEC.json required");
                            std::process::exit(2);
                        });
                    let txt = if f.trim_start().starts_with('{') {
                        f
                    } else {
                        std::fs::read_to_string(&f).unwrap_or_else(|e| {
                            eprintln!("cannot read {}: {}", f, e);
                            std::process::exit(2);
                        })
                    };
                    let spec: Value = serde_json::from_str(&txt).unwrap_or_else(|e| {
                        eprintln!("invalid spec JSON: {}", e);
                        std::process::exit(2);
                    });
                    json!({ "method": "workflow.applySpec", "params": {
                        "taskId": tid, "spec": spec, "start": !raw.iter().any(|a| a == "--no-start"),
                        "expectedGraphVersion": arg_val(&raw, "--ver").and_then(|s| s.parse::<i64>().ok()),
                        "actor": "workstation-cli", "reason": arg_val(&raw, "--reason").unwrap_or_else(|| "workstation workflow apply".into()),
                    } })
                }
                "validate" => {
                    let f = arg_val(&raw, "--file")
                        .or(arg_val(&raw, "--workflow-spec"))
                        .unwrap_or_else(|| {
                            eprintln!("--file SPEC.json required");
                            std::process::exit(2);
                        });
                    let txt = if f.trim_start().starts_with('{') {
                        f
                    } else {
                        std::fs::read_to_string(&f).unwrap_or_else(|e| {
                            eprintln!("cannot read {}: {}", f, e);
                            std::process::exit(2);
                        })
                    };
                    let spec: Value = serde_json::from_str(&txt).unwrap_or_else(|e| {
                        eprintln!("invalid spec JSON: {}", e);
                        std::process::exit(2);
                    });
                    json!({ "method": "workflow.validate", "params": {
                        "spec": spec, "cwd": arg_val(&raw, "--cwd"), "mode": if raw.iter().any(|a| a == "--template") { "template" } else { "instance" },
                    } })
                }
                "history" => {
                    json!({ "method": "workflow.history", "params": { "taskId": tid, "limit": arg_val(&raw, "--limit").and_then(|s| s.parse::<i64>().ok()).unwrap_or(30) } })
                }
                "rollback" => json!({ "method": "workflow.rollback", "params": {
                    "taskId": tid,
                    "targetGraphVersion": arg_val(&raw, "--version").or(arg_val(&raw, "--ver")).and_then(|s| s.parse::<i64>().ok()),
                    "expectedGraphVersion": arg_val(&raw, "--ver").and_then(|s| s.parse::<i64>().ok()),
                } }),
                _ => {
                    println!(
                        "{}",
                        json!({ "usage": "workstation workflow show|add|remove|retry|parallel ... | templates [--category C] [--query Q] | template-get --id ID | template-create --name N --file S.json [--id ID] | template-publish --id ID --file S.json [--note N] | apply --task T --file S.json [--no-start] | validate --file S.json [--cwd D] [--template] | history --task T | rollback --task T --version N" })
                    );
                    return;
                }
            }
        }
        "steer" => json!({ "method": "prompt.submit", "params": {
            "taskId": arg_val(&raw, "--task"), "text": arg_val(&raw, "--text").unwrap_or_default(),
            "mode": arg_val(&raw, "--mode").unwrap_or_else(|| "auto".into()),
        } }),
        "cancel" => {
            json!({ "method": "task.cancel", "params": { "taskId": arg_val(&raw, "--task").or_else(|| positional.get(1).cloned()) } })
        }
        "gates" | "gate" => {
            if positional.get(1).map(|s| s.as_str()) == Some("resolve") {
                let gid = arg_val(&raw, "--id").unwrap_or_default();
                let choice = match arg_val(&raw, "--choice") {
                    Some(c) => c,
                    None => {
                        let listed = pipe
                            .request(
                                "gate.list",
                                json!({ "status": "all", "limit": 500 }),
                                10_000,
                            )
                            .await;
                        let found = listed.ok().and_then(|v| {
                            v.get("gates").and_then(Value::as_array).and_then(|arr| {
                                arr.iter()
                                    .find(|g| {
                                        g.get("id").and_then(Value::as_str) == Some(gid.as_str())
                                    })
                                    .cloned()
                            })
                        });
                        match found {
                            Some(g) => {
                                let rec = g
                                    .get("recommended")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    .map(|s| s.to_string());
                                match rec {
                                    Some(r) => r,
                                    None => {
                                        let opts: Vec<&str> = g
                                            .get("choices")
                                            .and_then(Value::as_array)
                                            .map(|a| {
                                                a.iter()
                                                    .filter_map(|c| {
                                                        c.get("id").and_then(Value::as_str)
                                                    })
                                                    .collect()
                                            })
                                            .unwrap_or_default();
                                        println!(
                                            "{}",
                                            json!({ "error": { "code": "CHOICE_REQUIRED", "message": format!("未指定 --choice，且该门禁没有推荐选项；可选 choice: {:?}", opts) } })
                                        );
                                        std::process::exit(2);
                                    }
                                }
                            }
                            None => {
                                println!(
                                    "{}",
                                    json!({ "error": { "code": "CHOICE_REQUIRED", "message": "未找到该 gate，且未指定 --choice" } })
                                );
                                std::process::exit(2);
                            }
                        }
                    }
                };
                json!({ "method": "gate.resolve", "params": {
                    "gateId": gid, "choice": choice,
                    "note": arg_val(&raw, "--note").or_else(|| arg_val(&raw, "--text")),
                    "actionDigest": arg_val(&raw, "--digest"), "expectedRevision": arg_val(&raw, "--rev").and_then(|s| s.parse::<i64>().ok()),
                } })
            } else {
                json!({ "method": "gate.list", "params": { "status": arg_val(&raw, "--status") } })
            }
        }
        "pool" => {
            if positional.get(1).map(|s| s.as_str()) == Some("import") {
                let paths: Vec<String> = positional
                    .iter()
                    .skip(2)
                    .filter(|s| !s.contains('='))
                    .cloned()
                    .collect();
                json!({ "method": "pool.import", "params": { "paths": paths } })
            } else {
                json!({ "method": "pool.list", "params": {} })
            }
        }
        "devices" => json!({ "method": "device.list", "params": {} }),
        "diff" => {
            json!({ "method": "repo.diff", "params": { "taskId": arg_val(&raw, "--task"), "cwd": arg_val(&raw, "--cwd") } })
        }
        "schemas" => {
            println!(
                "{}",
                serde_json::to_string_pretty(&workstation_server::types::export_json_schemas())
                    .unwrap_or_default()
            );
            return;
        }
        _ => {
            println!(
                "{}",
                json!({ "commands": ["doctor","overview","list","get","launch","workflow","steer","cancel","gate","pool","devices","diff","schemas"] })
            );
            return;
        }
    };

    let method = req
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
    match pipe.request(&method, params, 120_000).await {
        Ok(v) => println!("{}", serde_json::to_string(&v).unwrap_or_default()),
        Err(e) => {
            println!(
                "{}",
                json!({ "error": { "code": e.code, "message": e.message, "reasonCode": e.reason_code } })
            );
            std::process::exit(3);
        }
    }
}
