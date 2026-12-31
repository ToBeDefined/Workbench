use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::mpsc::error::TryRecvError;

use crate::ndjson;

fn extract_request_id(line: &[u8]) -> Option<Value> {
    let v: Value = serde_json::from_slice(line).ok()?;
    let id = v.get("id")?;
    if id.is_null() { None } else { Some(id.clone()) }
}

async fn emit_status(
    stdout: &mut tokio::io::Stdout,
    state: &str,
    reason: Option<&str>,
    error: Option<&str>,
) -> bool {
    let mut data = json!({
        "kind": "status",
        "state": state,
    });
    if let Some(obj) = data.as_object_mut() {
        if let Some(r) = reason {
            obj.insert("reason".to_string(), json!(r));
        }
        if let Some(e) = error {
            obj.insert("error".to_string(), json!(e));
        }
    }
    let frame = ndjson::notification("bridge", data);
    ndjson::write_json_line(stdout, &frame).await.is_ok()
}

async fn reject_disconnected_id(stdout: &mut tokio::io::Stdout, id: &Value) -> bool {
    let frame = ndjson::response_err(
        id,
        "BRIDGE_DISCONNECTED",
        "workstation-server socket is disconnected",
        Some("bridge_disconnected"),
        true,
    );
    ndjson::write_json_line(stdout, &frame).await.is_ok()
}

async fn reject_disconnected_line(stdout: &mut tokio::io::Stdout, line: &[u8]) -> bool {
    if let Some(id) = extract_request_id(line) {
        return reject_disconnected_id(stdout, &id).await;
    }
    true
}

async fn fail_in_flight(
    stdout: &mut tokio::io::Stdout,
    in_flight: &mut HashMap<String, Value>,
) -> bool {
    for (_, id) in in_flight.drain() {
        if !reject_disconnected_id(stdout, &id).await {
            return false;
        }
    }
    true
}

async fn drain_disconnected_stdin(
    stdin_rx: &mut tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    stdout: &mut tokio::io::Stdout,
) -> bool {
    loop {
        match stdin_rx.try_recv() {
            Ok(line) => {
                if !reject_disconnected_line(stdout, &line).await {
                    return false;
                }
            }
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => return false,
        }
    }
}

async fn sleep_rejecting_stdin(
    duration: Duration,
    stdin_rx: &mut tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    stdout: &mut tokio::io::Stdout,
) -> bool {
    let sleep = tokio::time::sleep(duration);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut sleep => return true,
            msg = stdin_rx.recv() => {
                match msg {
                    Some(line) => {
                        if !reject_disconnected_line(stdout, &line).await {
                            return false;
                        }
                    }
                    None => return false,
                }
            }
        }
    }
}

pub async fn run_stdio_bridge(socket: String) {
    let (stdin_tx, mut stdin_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        let mut stdin = BufReader::new(tokio::io::stdin());
        loop {
            let mut line = Vec::new();
            match stdin.read_until(b'\n', &mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if line.iter().all(|b| b.is_ascii_whitespace()) {
                        continue;
                    }
                    if stdin_tx.send(line).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut stdout = tokio::io::stdout();
    let mut attempt = 0u32;
    let mut has_connected_once = false;
    let mut disconnected_emitted = false;

    loop {
        let stream = UnixStream::connect(&socket).await;
        let s = match stream {
            Ok(s) => s,
            Err(err) => {
                if !disconnected_emitted {
                    let err_msg = err.to_string();
                    if !emit_status(
                        &mut stdout,
                        "disconnected",
                        Some("connect_failed"),
                        Some(&err_msg),
                    )
                    .await
                    {
                        return;
                    }
                    disconnected_emitted = true;
                }
                if !drain_disconnected_stdin(&mut stdin_rx, &mut stdout).await {
                    return;
                }
                attempt += 1;
                let backoff = Duration::from_millis((200u64 * 2u64.pow(attempt.min(6))).min(5000));
                if !sleep_rejecting_stdin(backoff, &mut stdin_rx, &mut stdout).await {
                    return;
                }
                continue;
            }
        };

        attempt = 0;
        let conn_state = if has_connected_once {
            "reconnected"
        } else {
            "connected"
        };
        has_connected_once = true;
        if !emit_status(&mut stdout, conn_state, None, None).await {
            return;
        }

        let (r, mut w) = tokio::io::split(s);
        let mut reader = BufReader::new(r);
        let mut in_flight: HashMap<String, Value> = HashMap::new();
        let disconnect_reason;

        loop {
            let mut line = Vec::new();
            tokio::select! {
                res = async {
                    let n = reader.read_until(b'\n', &mut line).await?;
                    Ok::<usize, std::io::Error>(n)
                } => {
                    match res {
                        Ok(0) => {
                            disconnect_reason = "socket_eof";
                            break;
                        }
                        Err(_) => {
                            disconnect_reason = "socket_read_error";
                            break;
                        }
                        Ok(_) => {
                            if !in_flight.is_empty()
                                && let Some(id) = extract_request_id(&line)
                            {
                                in_flight.remove(&id.to_string());
                            }
                            if stdout.write_all(&line).await.is_err() || stdout.flush().await.is_err() {
                                return;
                            }
                        }
                    }
                }
                msg = stdin_rx.recv() => {
                    match msg {
                        Some(line) => {
                            let req_id = extract_request_id(&line);
                            if w.write_all(&line).await.is_err() || w.flush().await.is_err() {
                                if let Some(id) = req_id {
                                    in_flight.insert(id.to_string(), id);
                                }
                                disconnect_reason = "socket_write_error";
                                break;
                            }
                            if let Some(id) = req_id {
                                in_flight.insert(id.to_string(), id);
                            }
                        }
                        None => {
                            let _ = w.shutdown().await;
                            return;
                        }
                    }
                }
            }
        }

        if !emit_status(&mut stdout, "disconnected", Some(disconnect_reason), None).await {
            return;
        }
        disconnected_emitted = true;

        if !fail_in_flight(&mut stdout, &mut in_flight).await {
            return;
        }
        if !drain_disconnected_stdin(&mut stdin_rx, &mut stdout).await {
            return;
        }
        if !sleep_rejecting_stdin(Duration::from_millis(300), &mut stdin_rx, &mut stdout).await {
            return;
        }
    }
}
