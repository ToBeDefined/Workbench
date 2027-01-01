use serde::de::{self, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::mpsc::error::TryRecvError;

use crate::ndjson;

const BRIDGE_READ_BUF_INITIAL_CAP: usize = 16 * 1024;
const BRIDGE_READ_BUF_SHRINK_CAP: usize = 64 * 1024;

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum TopLevelField {
    Id,
    Ignore,
}

impl<'de> serde::Deserialize<'de> for TopLevelField {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct FieldVisitor;

        impl<'de> Visitor<'de> for FieldVisitor {
            type Value = TopLevelField;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object key")
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                if v == "id" {
                    Ok(TopLevelField::Id)
                } else {
                    Ok(TopLevelField::Ignore)
                }
            }
        }

        deserializer.deserialize_identifier(FieldVisitor)
    }
}

struct RequestIdProbe {
    id: Option<Value>,
}

impl<'de> serde::Deserialize<'de> for RequestIdProbe {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ProbeVisitor;

        impl<'de> Visitor<'de> for ProbeVisitor {
            type Value = RequestIdProbe;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut id: Option<Value> = None;
                while let Some(key) = map.next_key::<TopLevelField>()? {
                    match key {
                        TopLevelField::Id => {
                            id = map.next_value::<Option<Value>>()?;
                        }
                        TopLevelField::Ignore => {
                            let _: IgnoredAny = map.next_value()?;
                        }
                    }
                }
                Ok(RequestIdProbe { id })
            }
        }

        deserializer.deserialize_map(ProbeVisitor)
    }
}

fn extract_request_id(line: &[u8]) -> Option<Value> {
    let probe: RequestIdProbe = serde_json::from_slice(line).ok()?;
    probe.id.filter(|v| !v.is_null())
}

async fn emit_status<W: AsyncWrite + Unpin>(
    stdout: &mut W,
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

async fn reject_disconnected_id<W: AsyncWrite + Unpin>(stdout: &mut W, id: &Value) -> bool {
    let frame = ndjson::response_err(
        id,
        "BRIDGE_DISCONNECTED",
        "workstation-server socket is disconnected",
        Some("bridge_disconnected"),
        true,
    );
    ndjson::write_json_line(stdout, &frame).await.is_ok()
}

async fn reject_disconnected_line<W: AsyncWrite + Unpin>(stdout: &mut W, line: &[u8]) -> bool {
    if let Some(id) = extract_request_id(line) {
        return reject_disconnected_id(stdout, &id).await;
    }
    true
}

async fn fail_in_flight<W: AsyncWrite + Unpin>(
    stdout: &mut W,
    in_flight: &mut HashMap<String, Value>,
) -> bool {
    for (_, id) in in_flight.drain() {
        if !reject_disconnected_id(stdout, &id).await {
            return false;
        }
    }
    true
}

async fn drain_disconnected_stdin<W: AsyncWrite + Unpin>(
    stdin_rx: &mut tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    stdout: &mut W,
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

async fn sleep_rejecting_stdin<W: AsyncWrite + Unpin>(
    duration: Duration,
    stdin_rx: &mut tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    stdout: &mut W,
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
    let stdin = BufReader::new(tokio::io::stdin());
    let stdout = tokio::io::stdout();
    run_stdio_bridge_with_io(stdin, stdout, || {
        let socket = socket.clone();
        async move { UnixStream::connect(&socket).await }
    })
    .await;
}

pub(crate) async fn run_stdio_bridge_with_io<R, W, S, F, Fut>(
    mut stdin: R,
    mut stdout: W,
    mut connect: F,
) where
    R: AsyncBufRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin,
    S: AsyncRead + AsyncWrite + Unpin,
    F: FnMut() -> Fut,
    Fut: Future<Output = std::io::Result<S>>,
{
    let (stdin_tx, mut stdin_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let _stdin_guard = AbortOnDrop(tokio::spawn(async move {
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
    }));

    let mut attempt = 0u32;
    let mut has_connected_once = false;
    let mut disconnected_emitted = false;

    loop {
        let stream = connect().await;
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
        let mut line = Vec::with_capacity(BRIDGE_READ_BUF_INITIAL_CAP);
        let disconnect_reason;

        loop {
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
                            let write_ok = stdout.write_all(&line).await.is_ok()
                                && stdout.flush().await.is_ok();
                            line.clear();
                            if line.capacity() > BRIDGE_READ_BUF_SHRINK_CAP {
                                line.shrink_to(BRIDGE_READ_BUF_SHRINK_CAP);
                            }
                            if !write_ok {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ndjson::{NdjsonReader, write_json_line};
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};
    use tokio::io::ReadBuf;

    struct FailingWriteStream;

    impl AsyncRead for FailingWriteStream {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            Poll::Pending
        }
    }

    impl AsyncWrite for FailingWriteStream {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "simulated write error",
            )))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn connect_failed_backoff_timing_and_connected_status() {
        let (mut stdin_tx, stdin_rx) = tokio::io::duplex(4096);
        let (stdout_tx, stdout_rx) = tokio::io::duplex(4096);
        let mut out_reader = NdjsonReader::new(stdout_rx);

        let attempts = Arc::new(Mutex::new(Vec::<tokio::time::Instant>::new()));
        let attempts_c = attempts.clone();
        let (server_tx, mut server_rx) = tokio::sync::mpsc::unbounded_channel();

        let bridge_task = tokio::spawn(async move {
            run_stdio_bridge_with_io(BufReader::new(stdin_rx), stdout_tx, move || {
                let attempts_c = attempts_c.clone();
                let server_tx = server_tx.clone();
                async move {
                    let count = {
                        let mut guard = attempts_c.lock().unwrap();
                        guard.push(tokio::time::Instant::now());
                        guard.len()
                    };
                    if count <= 3 {
                        Err(std::io::Error::new(
                            std::io::ErrorKind::ConnectionRefused,
                            format!("refused #{count}"),
                        ))
                    } else {
                        let (client, server) = tokio::io::duplex(4096);
                        let _ = server_tx.send(server);
                        Ok(client)
                    }
                }
            })
            .await;
        });

        let f1 = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(f1["channel"], "bridge");
        assert_eq!(f1["data"]["state"], "disconnected");
        assert_eq!(f1["data"]["reason"], "connect_failed");
        assert!(f1["data"]["error"].as_str().unwrap().contains("refused #1"));

        let f2 = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(f2["channel"], "bridge");
        assert_eq!(f2["data"]["state"], "connected");

        let times = attempts.lock().unwrap().clone();
        assert_eq!(times.len(), 4);
        assert_eq!(
            times[1].duration_since(times[0]),
            Duration::from_millis(400)
        );
        assert_eq!(
            times[2].duration_since(times[1]),
            Duration::from_millis(800)
        );
        assert_eq!(
            times[3].duration_since(times[2]),
            Duration::from_millis(1600)
        );

        // Keep server alive until stdin closes, then verify clean exit.
        let _server = server_rx.recv().await.unwrap();
        stdin_tx.shutdown().await.unwrap();
        drop(stdin_tx);
        bridge_task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn disconnected_stdin_rejects_requests_and_exits_cleanly_on_eof() {
        let (mut stdin_tx, stdin_rx) = tokio::io::duplex(4096);
        let (stdout_tx, stdout_rx) = tokio::io::duplex(4096);
        let mut out_reader = NdjsonReader::new(stdout_rx);

        let bridge_task = tokio::spawn(async move {
            run_stdio_bridge_with_io(BufReader::new(stdin_rx), stdout_tx, || async {
                Err::<tokio::io::DuplexStream, _>(std::io::Error::new(
                    std::io::ErrorKind::ConnectionRefused,
                    "down",
                ))
            })
            .await;
        });

        let status = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(status["data"]["state"], "disconnected");
        assert_eq!(status["data"]["reason"], "connect_failed");

        // Send a notification (no id), null-id frame, and a request with id during sleep_rejecting_stdin.
        write_json_line(&mut stdin_tx, &json!({ "method": "notify" }))
            .await
            .unwrap();
        write_json_line(&mut stdin_tx, &json!({ "id": null, "method": "null_id" }))
            .await
            .unwrap();
        write_json_line(&mut stdin_tx, &json!({ "id": "req-1", "method": "ping" }))
            .await
            .unwrap();

        let rejected = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(rejected["id"], "req-1");
        assert_eq!(rejected["error"]["code"], "BRIDGE_DISCONNECTED");
        assert_eq!(rejected["error"]["reasonCode"], "bridge_disconnected");
        assert_eq!(rejected["error"]["retryable"], true);

        // Close stdin during backoff sleep; bridge must exit cleanly.
        drop(stdin_tx);
        bridge_task.await.unwrap();
        assert_eq!(out_reader.next_value().await.unwrap(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn socket_eof_fails_in_flight_and_reconnects_with_reconnected_status() {
        let (mut stdin_tx, stdin_rx) = tokio::io::duplex(4096);
        let (stdout_tx, stdout_rx) = tokio::io::duplex(4096);
        let mut out_reader = NdjsonReader::new(stdout_rx);

        let (server_tx, mut server_rx) = tokio::sync::mpsc::unbounded_channel();
        let bridge_task = tokio::spawn(async move {
            run_stdio_bridge_with_io(BufReader::new(stdin_rx), stdout_tx, move || {
                let server_tx = server_tx.clone();
                async move {
                    let (client, server) = tokio::io::duplex(4096);
                    let _ = server_tx.send(server);
                    Ok(client)
                }
            })
            .await;
        });

        let connected = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(connected["data"]["state"], "connected");

        let server1 = server_rx.recv().await.unwrap();
        let (s1_r, mut s1_w) = tokio::io::split(server1);
        let mut s1_reader = NdjsonReader::new(s1_r);

        // Request 1 succeeds and is removed from in_flight.
        write_json_line(&mut stdin_tx, &json!({ "id": 1, "method": "ok" }))
            .await
            .unwrap();
        let seen1 = s1_reader.next_value().await.unwrap().unwrap();
        assert_eq!(seen1["id"], 1);
        write_json_line(&mut s1_w, &json!({ "id": 1, "result": { "ok": true } }))
            .await
            .unwrap();
        let resp1 = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(resp1["id"], 1);
        assert_eq!(resp1["result"]["ok"], true);

        // Requests 2 and 3 remain in-flight when server1 closes.
        write_json_line(&mut stdin_tx, &json!({ "id": 2, "method": "hang" }))
            .await
            .unwrap();
        write_json_line(&mut stdin_tx, &json!({ "id": 3, "method": "hang" }))
            .await
            .unwrap();
        assert_eq!(s1_reader.next_value().await.unwrap().unwrap()["id"], 2);
        assert_eq!(s1_reader.next_value().await.unwrap().unwrap()["id"], 3);

        drop(s1_w);
        drop(s1_reader);

        let disc = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(disc["data"]["state"], "disconnected");
        assert_eq!(disc["data"]["reason"], "socket_eof");

        let mut failed_ids = Vec::new();
        for _ in 0..2 {
            let err_frame = out_reader.next_value().await.unwrap().unwrap();
            assert_eq!(err_frame["error"]["code"], "BRIDGE_DISCONNECTED");
            failed_ids.push(err_frame["id"].as_i64().unwrap());
        }
        failed_ids.sort();
        assert_eq!(failed_ids, vec![2, 3]);

        let reconnected = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(reconnected["data"]["state"], "reconnected");

        // Verify forwarding resumes on the second connection.
        let server2 = server_rx.recv().await.unwrap();
        let (s2_r, mut s2_w) = tokio::io::split(server2);
        let mut s2_reader = NdjsonReader::new(s2_r);

        write_json_line(&mut stdin_tx, &json!({ "id": 4, "method": "after" }))
            .await
            .unwrap();
        assert_eq!(s2_reader.next_value().await.unwrap().unwrap()["id"], 4);
        write_json_line(&mut s2_w, &json!({ "id": 4, "result": "done" }))
            .await
            .unwrap();
        let resp4 = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(resp4["id"], 4);
        assert_eq!(resp4["result"], "done");

        drop(stdin_tx);
        bridge_task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn socket_write_error_fails_request_and_disconnects() {
        let (mut stdin_tx, stdin_rx) = tokio::io::duplex(4096);
        let (stdout_tx, stdout_rx) = tokio::io::duplex(4096);
        let mut out_reader = NdjsonReader::new(stdout_rx);

        let connect_count = Arc::new(Mutex::new(0usize));
        let connect_count_c = connect_count.clone();

        let bridge_task = tokio::spawn(async move {
            run_stdio_bridge_with_io(BufReader::new(stdin_rx), stdout_tx, move || {
                let connect_count_c = connect_count_c.clone();
                async move {
                    let mut n = connect_count_c.lock().unwrap();
                    *n += 1;
                    if *n == 1 {
                        Ok(FailingWriteStream)
                    } else {
                        Err(std::io::Error::new(
                            std::io::ErrorKind::ConnectionRefused,
                            "stopped",
                        ))
                    }
                }
            })
            .await;
        });

        let connected = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(connected["data"]["state"], "connected");

        write_json_line(&mut stdin_tx, &json!({ "id": "w-1", "method": "boom" }))
            .await
            .unwrap();

        let disc = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(disc["data"]["state"], "disconnected");
        assert_eq!(disc["data"]["reason"], "socket_write_error");

        let failed = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(failed["id"], "w-1");
        assert_eq!(failed["error"]["code"], "BRIDGE_DISCONNECTED");

        drop(stdin_tx);
        bridge_task.await.unwrap();
    }

    #[tokio::test]
    async fn fail_in_flight_and_drain_disconnected_stdin_work_with_generic_writer() {
        let mut buf = Vec::new();
        let mut in_flight = HashMap::new();
        in_flight.insert("a".to_string(), json!("a"));
        assert!(fail_in_flight(&mut buf, &mut in_flight).await);
        assert!(in_flight.is_empty());

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(b"{\"id\":\"queued\"}\n".to_vec()).unwrap();
        tx.send(b"{\"method\":\"no-id\"}\n".to_vec()).unwrap();
        assert!(drain_disconnected_stdin(&mut rx, &mut buf).await);

        let mut reader = NdjsonReader::new(std::io::Cursor::new(buf));
        let first = reader.next_value().await.unwrap().unwrap();
        assert_eq!(first["id"], "a");
        assert_eq!(first["error"]["code"], "BRIDGE_DISCONNECTED");
        let second = reader.next_value().await.unwrap().unwrap();
        assert_eq!(second["id"], "queued");
        assert_eq!(second["error"]["code"], "BRIDGE_DISCONNECTED");
        assert_eq!(reader.next_value().await.unwrap(), None);

        drop(tx);
        let mut buf2 = Vec::new();
        assert!(!drain_disconnected_stdin(&mut rx, &mut buf2).await);
    }

    #[test]
    fn extract_request_id_handles_all_edge_cases_without_dom() {
        assert_eq!(
            extract_request_id(br#"{"id":"req-1","method":"ping"}"#),
            Some(json!("req-1"))
        );
        assert_eq!(
            extract_request_id(br#"{"method":"ping","id":42}"#),
            Some(json!(42))
        );
        assert_eq!(extract_request_id(br#"{"id":-7}"#), Some(json!(-7)));
        assert_eq!(extract_request_id(br#"{"id":0}"#), Some(json!(0)));
        assert_eq!(
            extract_request_id(br#"{"id":null,"method":"notify"}"#),
            None
        );
        assert_eq!(
            extract_request_id(br#"{"method":"notify","params":{"id":"nested"}}"#),
            None
        );
        assert_eq!(
            extract_request_id(
                br#"{"params":{"id":"inner","list":[{"id":99}]},"id":"outer","extra":[1,2,3]}"#
            ),
            Some(json!("outer"))
        );
        // Duplicate top-level id: last value wins, matching serde_json::Value.
        assert_eq!(
            extract_request_id(br#"{"id":"first","id":"second"}"#),
            Some(json!("second"))
        );
        assert_eq!(extract_request_id(br#"{"id":"first","id":null}"#), None);
        // Non-object JSON values.
        assert_eq!(extract_request_id(br#"[1,2,3]"#), None);
        assert_eq!(extract_request_id(br#""hello""#), None);
        assert_eq!(extract_request_id(br#"123"#), None);
        assert_eq!(extract_request_id(br#"true"#), None);
        assert_eq!(extract_request_id(br#"null"#), None);
        // Malformed JSON.
        assert_eq!(extract_request_id(br#"{"id":1"#), None);
        assert_eq!(extract_request_id(b"not-json"), None);
        assert_eq!(extract_request_id(b""), None);
    }

    #[tokio::test(start_paused = true)]
    async fn interleaved_partial_server_read_and_stdin_select_preserves_frame() {
        let (mut stdin_tx, stdin_rx) = tokio::io::duplex(64 * 1024);
        let (stdout_tx, stdout_rx) = tokio::io::duplex(256 * 1024);
        let mut out_reader = NdjsonReader::new(stdout_rx);

        let (server_tx, mut server_rx) = tokio::sync::mpsc::unbounded_channel();
        let bridge_task = tokio::spawn(async move {
            run_stdio_bridge_with_io(BufReader::new(stdin_rx), stdout_tx, move || {
                let server_tx = server_tx.clone();
                async move {
                    let (client, server) = tokio::io::duplex(256 * 1024);
                    let _ = server_tx.send(server);
                    Ok(client)
                }
            })
            .await;
        });

        let connected = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(connected["data"]["state"], "connected");

        let server = server_rx.recv().await.unwrap();
        let (s_r, mut s_w) = tokio::io::split(server);
        let mut s_reader = NdjsonReader::new(s_r);

        // Send req 1 so in_flight is non-empty.
        write_json_line(&mut stdin_tx, &json!({ "id": "r1", "method": "work" }))
            .await
            .unwrap();
        assert_eq!(s_reader.next_value().await.unwrap().unwrap()["id"], "r1");

        // Write ONLY the first half of the server response (no trailing newline yet).
        s_w.write_all(br#"{"id":"r1","result":{"pa"#).await.unwrap();
        s_w.flush().await.unwrap();
        tokio::task::yield_now().await;

        // While read_until holds partial bytes in `line`, send a second stdin request
        // so the `stdin_rx.recv()` branch wins `tokio::select!`.
        write_json_line(&mut stdin_tx, &json!({ "id": "r2", "method": "ping" }))
            .await
            .unwrap();
        assert_eq!(s_reader.next_value().await.unwrap().unwrap()["id"], "r2");

        // Now complete the first server response; partial bytes must still be intact.
        s_w.write_all(b"rt\":\"intact\"}}\n").await.unwrap();
        s_w.flush().await.unwrap();

        let resp1 = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(resp1["id"], "r1");
        assert_eq!(resp1["result"]["part"], "intact");

        // Also send an oversized (>64 KiB) response to exercise buffer shrink and reuse.
        let big_pad = "x".repeat(96 * 1024);
        write_json_line(
            &mut s_w,
            &json!({ "id": "r2", "result": { "pad": big_pad } }),
        )
        .await
        .unwrap();
        let resp2 = out_reader.next_value().await.unwrap().unwrap();
        assert_eq!(resp2["id"], "r2");
        assert_eq!(resp2["result"]["pad"].as_str().unwrap().len(), 96 * 1024);

        drop(stdin_tx);
        bridge_task.await.unwrap();
    }
}
