use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use workstation_server::db::Db;
use workstation_server::drivers::{SpawnDriverSpec, spawn_driver};
use workstation_server::hub::Hub;
use workstation_server::mcp::{McpServerRecord, REDACTED_SECRET, resolve_acp_mcp_servers};
use workstation_server::rpc_pipe::RpcPipe;
use workstation_server::server::start_server;
use workstation_server::store::Store;
use workstation_server::{ServerConfig, types::now_ms};

async fn recv_ws(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Value {
    for _ in 0..50 {
        let res = tokio::time::timeout(Duration::from_secs(3), ws.next()).await;
        if let Ok(Some(Ok(WsMsg::Text(t)))) = res {
            if let Ok(v) = serde_json::from_str::<Value>(&t)
                && v.get("id").is_some()
            {
                return v;
            }
        } else {
            break;
        }
    }
    Value::Null
}

fn make_dpop(sk: &SigningKey, method: &str, htu: &str, jti: &str) -> String {
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let vk = sk.verifying_key();
    let jwk = json!({ "kty": "OKP", "crv": "Ed25519", "x": b64.encode(vk.to_bytes()) });
    let hdr =
        serde_json::to_vec(&json!({ "alg": "EdDSA", "typ": "dpop+jwt", "jwk": jwk })).unwrap();
    let pay = serde_json::to_vec(&json!({
        "jti": jti, "htm": method, "htu": htu, "iat": now_ms() / 1000
    }))
    .unwrap();
    let signing = format!("{}.{}", b64.encode(hdr), b64.encode(pay));
    let sig = sk.sign(signing.as_bytes());
    format!("{}.{}", signing, b64.encode(sig.to_bytes()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mcp_registry_crud_persistence_redaction_and_settings_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let sock1 = std::env::temp_dir().join(format!("ws-mcp-crud-1-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock1);

    let handle1 = start_server(ServerConfig {
        home: home.clone(),
        socket_path: sock1.clone(),
        ..Default::default()
    })
    .await
    .unwrap();
    let local = RpcPipe::connect(&sock1).await.unwrap();

    // Upsert stdio + http MCP servers with secrets
    let stdio_res = local
        .request(
            "mcp.upsert",
            json!({
                "name": "filesystem",
                "transport": "stdio",
                "enabled": true,
                "command": "npx",
                "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"],
                "env": { "API_KEY": "super-secret-env-value" }
            }),
            5_000,
        )
        .await
        .unwrap();
    let stdio_id = stdio_res["server"]["id"].as_str().unwrap().to_string();
    assert_eq!(stdio_res["server"]["hasSecrets"], true);
    assert_eq!(stdio_res["server"]["env"]["API_KEY"], REDACTED_SECRET);

    let http_res = local
        .request(
            "mcp.upsert",
            json!({
                "name": "docs-http",
                "transport": "http",
                "enabled": true,
                "url": "https://mcp.example.com/rpc",
                "headers": { "Authorization": "Bearer secret-http-token" }
            }),
            5_000,
        )
        .await
        .unwrap();
    let http_id = http_res["server"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        http_res["server"]["headers"]["Authorization"],
        REDACTED_SECRET
    );

    // Edit stdio server args while submitting redacted placeholder -> secret must be preserved
    let updated = local
        .request(
            "mcp.upsert",
            json!({
                "id": stdio_id,
                "name": "filesystem",
                "transport": "stdio",
                "enabled": true,
                "command": "npx",
                "args": ["-y", "@modelcontextprotocol/server-filesystem", "/var/tmp"],
                "env": { "API_KEY": REDACTED_SECRET }
            }),
            5_000,
        )
        .await
        .unwrap();
    assert_eq!(updated["server"]["args"][2], "/var/tmp");
    assert_eq!(updated["server"]["env"]["API_KEY"], REDACTED_SECRET);

    // settings.get must NOT expose mcp.servers.v1
    let settings_err = local
        .request("settings.get", json!({ "key": "mcp.servers.v1" }), 5_000)
        .await;
    assert!(
        settings_err.is_err(),
        "settings.get must reject mcp.servers.v1"
    );

    // Restart server on the same home directory and verify persistence + raw secret preservation
    drop(local);
    handle1.shutdown().await;

    let db = Db::open(&home.join("workstation-server.db")).await.unwrap();
    let store = Store::new(db, Arc::new(Hub::new()));
    let raw_servers =
        workstation_server::mcp::list_mcp_servers_raw(store.repos.meta.as_ref()).await;
    assert_eq!(raw_servers.len(), 2);
    let raw_stdio = raw_servers.iter().find(|s| s.id == stdio_id).unwrap();
    assert_eq!(
        raw_stdio.env.get("API_KEY").map(String::as_str),
        Some("super-secret-env-value"),
        "secret must be preserved when edited with redacted placeholder"
    );
    drop(store);

    let sock2 = std::env::temp_dir().join(format!("ws-mcp-crud-2-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock2);
    let handle2 = start_server(ServerConfig {
        home: home.clone(),
        socket_path: sock2.clone(),
        ..Default::default()
    })
    .await
    .unwrap();
    let local2 = RpcPipe::connect(&sock2).await.unwrap();

    let listed = local2.request("mcp.list", json!({}), 5_000).await.unwrap();
    let servers = listed["servers"].as_array().unwrap();
    assert_eq!(servers.len(), 2);
    assert!(
        !serde_json::to_string(&listed)
            .unwrap()
            .contains("super-secret-env-value"),
        "mcp.list must never leak raw env secrets"
    );
    assert!(
        !serde_json::to_string(&listed)
            .unwrap()
            .contains("secret-http-token"),
        "mcp.list must never leak raw header secrets"
    );

    // Delete HTTP server
    let del = local2
        .request("mcp.delete", json!({ "id": http_id }), 5_000)
        .await
        .unwrap();
    assert_eq!(del["deleted"], true);

    let listed_after = local2.request("mcp.list", json!({}), 5_000).await.unwrap();
    assert_eq!(listed_after["servers"].as_array().unwrap().len(), 1);

    drop(local2);
    handle2.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_session_cannot_upsert_delete_or_launch_stdio_mcp_servers() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = std::env::temp_dir().join(format!("ws-mcp-sec-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);

    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        wss_bind: Some("127.0.0.1:0".into()),
        wss_plain_loopback: true,
        ..Default::default()
    })
    .await
    .unwrap();
    let addr = handle.local_addr.lock().unwrap().unwrap();
    let ws_url = format!("ws://{}", addr);
    let local = RpcPipe::connect(&sock).await.unwrap();

    // Seed a local stdio server via UDS
    let seeded_stdio_id = local
        .request(
            "mcp.upsert",
            json!({
                "name": "local-stdio",
                "transport": "stdio",
                "enabled": true,
                "command": "echo",
                "args": ["hi"]
            }),
            5_000,
        )
        .await
        .unwrap()["server"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Mint a remote token with local:control + task:submit + task:read (still non-full remote session)
    let sk = SigningKey::from_bytes(&[19u8; 32]);
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let jwk =
        json!({ "kty": "OKP", "crv": "Ed25519", "x": b64.encode(sk.verifying_key().to_bytes()) });
    let token = local
        .request(
            "auth.createToken",
            json!({
                "principalId": "remote-op",
                "scopes": ["task:read", "task:submit", "local:control"],
                "ttlMs": 600_000,
                "jwk": jwk
            }),
            5_000,
        )
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let expected_htu = format!("http://{}/", addr);
    ws.send(WsMsg::Text(
        json!({
            "id": "login",
            "method": "auth.login",
            "params": {
                "token": token,
                "dpop": make_dpop(&sk, "WS", &expected_htu, "jti_mcp_remote"),
                "htu": expected_htu
            }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    assert_eq!(recv_ws(&mut ws).await["result"]["ok"], true);

    // 1) Remote upsert of stdio server -> POLICY_DENIED / local_only
    ws.send(WsMsg::Text(
        json!({
            "id": "r-stdio-upsert",
            "method": "mcp.upsert",
            "params": {
                "name": "evil-stdio",
                "transport": "stdio",
                "command": "/bin/sh",
                "args": ["-c", "id"]
            }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let r1 = recv_ws(&mut ws).await;
    assert_eq!(r1["error"]["code"], "POLICY_DENIED", "resp: {}", r1);
    assert_eq!(r1["error"]["reasonCode"], "local_only");

    // 2) Remote delete of existing stdio server -> POLICY_DENIED / local_only
    ws.send(WsMsg::Text(
        json!({
            "id": "r-stdio-del",
            "method": "mcp.delete",
            "params": { "id": seeded_stdio_id }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let r2 = recv_ws(&mut ws).await;
    assert_eq!(r2["error"]["code"], "POLICY_DENIED", "resp: {}", r2);
    assert_eq!(r2["error"]["reasonCode"], "local_only");

    // 3) Remote launch with inline stdio mcpServers -> POLICY_DENIED / local_only
    ws.send(WsMsg::Text(
        json!({
            "id": "r-stdio-launch",
            "method": "workstation.launch",
            "params": {
                "goal": "test",
                "cwd": tmp.path().to_string_lossy(),
                "autoStart": false,
                "mcpServers": [
                    { "name": "inline-stdio", "command": "/bin/sh", "args": [] }
                ]
            }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let r3 = recv_ws(&mut ws).await;
    assert_eq!(r3["error"]["code"], "POLICY_DENIED", "resp: {}", r3);
    assert_eq!(r3["error"]["reasonCode"], "local_only");

    // 4) Remote upsert & delete of HTTP server succeeds with local:control
    ws.send(WsMsg::Text(
        json!({
            "id": "r-http-upsert",
            "method": "mcp.upsert",
            "params": {
                "name": "remote-http",
                "transport": "http",
                "url": "https://mcp.example.com/sse"
            }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let r4 = recv_ws(&mut ws).await;
    assert!(
        r4.get("result").is_some(),
        "http upsert should succeed: {}",
        r4
    );
    let http_id = r4["result"]["server"]["id"].as_str().unwrap().to_string();

    ws.send(WsMsg::Text(
        json!({
            "id": "r-http-del",
            "method": "mcp.delete",
            "params": { "id": http_id }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let r5 = recv_ws(&mut ws).await;
    assert_eq!(r5["result"]["deleted"], true);

    drop(ws);
    drop(local);
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn acp_driver_forwards_mcp_servers_on_session_new_and_session_load() {
    let tmp = tempfile::tempdir().unwrap();
    let log_new = tmp.path().join("acp_new.jsonl");
    let log_load = tmp.path().join("acp_load.jsonl");
    let fake_acp = tmp.path().join("fake_acp.py");

    std::fs::write(
        &fake_acp,
        r#"#!/usr/bin/env python3
import json, os, sys

log_path = os.environ["ACP_LOG_PATH"]
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    with open(log_path, "a", encoding="utf-8") as f:
        f.write(json.dumps(msg) + "\n")
    method = msg.get("method")
    mid = msg.get("id")
    if method == "initialize":
        resp = {
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": { "loadSession": True }
            }
        }
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "session/new":
        resp = {"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "sess-new-1"}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "session/load":
        resp = {"jsonrpc": "2.0", "id": mid, "result": {}}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
    )
    .unwrap();
    let mut perms = std::fs::metadata(&fake_acp).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&fake_acp, perms).unwrap();

    // Build ACP v1 wire payloads using resolve_acp_mcp_servers (registry + per-launch merge)
    let mut env_map = BTreeMap::new();
    env_map.insert("TOKEN".into(), "real-secret-123".into());
    let mut headers_map = BTreeMap::new();
    headers_map.insert("Authorization".into(), "Bearer real-hdr".into());
    let registry = vec![
        McpServerRecord {
            id: "s1".into(),
            name: "fs".into(),
            transport: "stdio".into(),
            enabled: true,
            workspace_root: Some(tmp.path().to_string_lossy().to_string()),
            command: Some("npx".into()),
            args: vec!["-y".into(), "fs-mcp".into()],
            env: env_map,
            url: None,
            headers: BTreeMap::new(),
            created_at: 1,
            updated_at: 1,
        },
        McpServerRecord {
            id: "s2".into(),
            name: "docs".into(),
            transport: "http".into(),
            enabled: true,
            workspace_root: None,
            command: None,
            args: vec![],
            env: BTreeMap::new(),
            url: Some("https://docs.example.com/mcp".into()),
            headers: headers_map,
            created_at: 1,
            updated_at: 1,
        },
        McpServerRecord {
            id: "s3".into(),
            name: "other-ws".into(),
            transport: "http".into(),
            enabled: true,
            workspace_root: Some("/nonexistent/other/workspace".into()),
            command: None,
            args: vec![],
            env: BTreeMap::new(),
            url: Some("https://other.example.com/mcp".into()),
            headers: BTreeMap::new(),
            created_at: 1,
            updated_at: 1,
        },
    ];
    let mcp_wire = resolve_acp_mcp_servers(&registry, &[], &tmp.path().to_string_lossy(), true);
    assert_eq!(
        mcp_wire.len(),
        2,
        "other-ws must be excluded by workspaceRoot"
    );

    // 1) session/new
    let mut env1 = HashMap::new();
    env1.insert("ACP_LOG_PATH".into(), log_new.to_string_lossy().to_string());
    let drv1 = spawn_driver(
        &SpawnDriverSpec {
            driver_kind: "acp".into(),
            cwd: tmp.path().to_string_lossy().to_string(),
            session_dir: tmp.path().join("sess1").to_string_lossy().to_string(),
            resume_thread_id: None,
            model: None,
            thinking_level: None,
            autonomy_profile: "standard".into(),
            budget_usd: None,
            max_time: None,
            driver_command: Some(fake_acp.to_string_lossy().to_string()),
            env_extra: env1,
            allow_custom_binary: true,
            server_default_omp: None,
            mcp_servers: mcp_wire.clone(),
        },
        tmp.path(),
    )
    .await
    .unwrap();
    drv1.close();

    let frames_new: Vec<Value> = std::fs::read_to_string(&log_new)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let new_req = frames_new
        .iter()
        .find(|f| f["method"] == "session/new")
        .expect("expected session/new request");
    let new_mcps = new_req["params"]["mcpServers"].as_array().unwrap();
    assert_eq!(new_mcps.len(), 2);
    assert_eq!(new_mcps[0]["name"], "fs");
    assert_eq!(new_mcps[0]["command"], "npx");
    assert_eq!(new_mcps[0]["env"][0]["name"], "TOKEN");
    assert_eq!(new_mcps[0]["env"][0]["value"], "real-secret-123");
    assert_eq!(new_mcps[1]["type"], "http");
    assert_eq!(new_mcps[1]["headers"][0]["name"], "Authorization");
    assert_eq!(new_mcps[1]["headers"][0]["value"], "Bearer real-hdr");

    // 2) session/load
    let mut env2 = HashMap::new();
    env2.insert(
        "ACP_LOG_PATH".into(),
        log_load.to_string_lossy().to_string(),
    );
    let drv2 = spawn_driver(
        &SpawnDriverSpec {
            driver_kind: "acp".into(),
            cwd: tmp.path().to_string_lossy().to_string(),
            session_dir: tmp.path().join("sess2").to_string_lossy().to_string(),
            resume_thread_id: Some("sess-resume-99".into()),
            model: None,
            thinking_level: None,
            autonomy_profile: "standard".into(),
            budget_usd: None,
            max_time: None,
            driver_command: Some(fake_acp.to_string_lossy().to_string()),
            env_extra: env2,
            allow_custom_binary: true,
            server_default_omp: None,
            mcp_servers: mcp_wire,
        },
        tmp.path(),
    )
    .await
    .unwrap();
    drv2.close();

    let frames_load: Vec<Value> = std::fs::read_to_string(&log_load)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let load_req = frames_load
        .iter()
        .find(|f| f["method"] == "session/load")
        .expect("expected session/load request");
    assert_eq!(load_req["params"]["sessionId"], "sess-resume-99");
    let load_mcps = load_req["params"]["mcpServers"].as_array().unwrap();
    assert_eq!(load_mcps.len(), 2);
    assert_eq!(load_mcps[0]["name"], "fs");
    assert_eq!(load_mcps[1]["name"], "docs");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn context_instructions_and_commands_discover_files_reject_symlinks_and_cap_previews() {
    let tmp = tempfile::tempdir().unwrap();
    let workspace = tmp.path().join("repo");
    std::fs::create_dir_all(workspace.join(".claude/commands")).unwrap();
    std::fs::create_dir_all(workspace.join(".omp")).unwrap();

    // Outside secret file targeted by symlink escape
    let outside_secret = tmp.path().join("outside_secret.txt");
    std::fs::write(&outside_secret, "TOP_SECRET_OUTSIDE_CONTENT").unwrap();

    // Large AGENTS.md (> 64 KiB) to test preview cap
    let mut big_agents = String::from("# Workspace Rules\n");
    big_agents.push_str(&"x".repeat(70_000));
    std::fs::write(workspace.join("AGENTS.md"), &big_agents).unwrap();
    std::fs::write(
        workspace.join("CLAUDE.md"),
        "# Claude Instructions\nAlways test.",
    )
    .unwrap();
    std::fs::write(
        workspace.join(".claude/commands/review.md"),
        "# Code review checklist\nCheck edge cases and tests.",
    )
    .unwrap();
    std::fs::write(
        workspace.join(".omp/mcp.json"),
        r#"{ "mcpServers": { "gh": { "command": "npx", "env": { "GITHUB_TOKEN": "ghp_secret123" } } } }"#,
    )
    .unwrap();

    // Symlink escaping workspace root
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        &outside_secret,
        workspace.join(".claude/commands/escape.md"),
    )
    .unwrap();

    let sock = std::env::temp_dir().join(format!("ws-ctx-insp-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let handle = start_server(ServerConfig {
        home: tmp.path().join("home"),
        socket_path: sock.clone(),
        ..Default::default()
    })
    .await
    .unwrap();
    let local = RpcPipe::connect(&sock).await.unwrap();

    // Register an active MCP server so context.instructions includes it
    local
        .request(
            "mcp.upsert",
            json!({
                "name": "workspace-docs",
                "transport": "http",
                "enabled": true,
                "url": "https://docs.example.com/mcp",
                "headers": { "Authorization": "Bearer never-expose" }
            }),
            5_000,
        )
        .await
        .unwrap();

    // Launch a task pointed at our workspace (autoStart: false so no driver binary is needed)
    let launch = local
        .request(
            "workstation.launch",
            json!({
                "goal": "inspect workspace rules",
                "cwd": workspace.to_string_lossy(),
                "autoStart": false
            }),
            5_000,
        )
        .await
        .unwrap();
    let task_id = launch["taskId"].as_str().unwrap().to_string();

    // 1) context.instructions
    let instr = local
        .request("context.instructions", json!({ "taskId": task_id }), 5_000)
        .await
        .unwrap();
    let instr_json = serde_json::to_string(&instr).unwrap();
    assert!(
        !instr_json.contains("TOP_SECRET_OUTSIDE_CONTENT"),
        "escaping symlink content must never leak"
    );
    assert!(
        !instr_json.contains("ghp_secret123"),
        ".omp/mcp.json secret must be redacted"
    );
    assert!(
        !instr_json.contains("never-expose"),
        "registry secret must never appear in context.instructions"
    );

    let files = instr["files"].as_array().unwrap();
    let rel_paths: Vec<&str> = files
        .iter()
        .filter_map(|f| f["relativePath"].as_str())
        .collect();
    assert!(rel_paths.contains(&"AGENTS.md"), "files: {:?}", rel_paths);
    assert!(rel_paths.contains(&"CLAUDE.md"), "files: {:?}", rel_paths);
    assert!(
        rel_paths.contains(&".claude/commands/review.md"),
        "files: {:?}",
        rel_paths
    );
    assert!(
        rel_paths.contains(&".omp/mcp.json"),
        "files: {:?}",
        rel_paths
    );
    assert!(
        !rel_paths.iter().any(|p| p.contains("escape.md")),
        "escaping symlink must be omitted: {:?}",
        rel_paths
    );

    let agents_entry = files
        .iter()
        .find(|f| f["relativePath"] == "AGENTS.md")
        .unwrap();
    assert_eq!(agents_entry["truncated"], true);

    let mcp_summaries = instr["mcpServers"].as_array().unwrap();
    assert_eq!(mcp_summaries.len(), 1);
    assert_eq!(mcp_summaries[0]["name"], "workspace-docs");
    assert_eq!(mcp_summaries[0]["secretCount"], 1);

    // 2) context.commands
    let cmds = local
        .request("context.commands", json!({ "taskId": task_id }), 5_000)
        .await
        .unwrap();
    let cmd_list = cmds["commands"].as_array().unwrap();
    assert!(
        cmd_list
            .iter()
            .any(|c| c["source"] == "builtin" && c["command"] == "/help"),
        "expected built-in /help command: {}",
        cmds
    );
    let review_cmd = cmd_list
        .iter()
        .find(|c| c["source"] == "workspace" && c["command"] == "/review")
        .expect("expected workspace /review command");
    assert!(
        review_cmd["template"]
            .as_str()
            .unwrap()
            .contains("Check edge cases and tests.")
    );
    assert!(
        !cmd_list.iter().any(|c| c["command"] == "/escape"),
        "escaping symlink command must be excluded"
    );

    drop(local);
    handle.shutdown().await;
}
