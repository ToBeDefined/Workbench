use super::*;

pub(super) enum WsCmd {
    Call {
        id: String,
        method: String,
        params: Value,
        timeout: Duration,
        reply: mpsc::Sender<Result<Value, RpcError>>,
    },
    Close,
}

pub(super) struct WsShared {
    pub(super) url: String,
    pub(super) htu: String,
    pub(super) ca_pem: Option<Vec<u8>>,
    pub(super) insecure: bool,
    pub(super) heartbeat: WsHeartbeatConfig,
    pub(super) token: Mutex<String>,
    pub(super) dpop: Arc<DPoPKey>,
    pub(super) seq: AtomicU64,
    pub(super) connected: AtomicBool,
    pub(super) closed: AtomicBool,
    pub(super) last_error: Mutex<String>,
    pub(super) scopes: Mutex<Vec<String>>,
    pub(super) cmd_tx: tokio::sync::mpsc::UnboundedSender<WsCmd>,
    pub(super) on_lifecycle: LifecycleCallback,
    pub(super) on_push: PushCallback,
}

pub struct WsClient {
    pub(super) shared: Arc<WsShared>,
}

impl WsClient {
    pub fn validate_url(raw_url: &str) -> Result<(String, String), RpcError> {
        if !(raw_url.starts_with("wss://") || raw_url.starts_with("ws://")) {
            return Err(RpcError::transport(
                "INVALID_URL",
                "INVALID_WS_SCHEME",
                Value::Null,
            ));
        }
        let mut url = raw_url.trim_end_matches('/').to_string();
        if url.matches('/').count() == 2 {
            url.push_str("/workstation");
        }
        let htu = derive_dpop_htu(&url)
            .ok_or_else(|| RpcError::transport("INVALID_URL", "INVALID_DPOP_HTU", Value::Null))?;
        Ok((url, htu))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_lifecycle(
        raw_url: &str,
        token: &str,
        dpop: Arc<DPoPKey>,
        ca_pem: Option<Vec<u8>>,
        insecure: bool,
        on_lifecycle: LifecycleCallback,
        on_push: PushCallback,
    ) -> Result<Arc<Self>, RpcError> {
        Self::new_with_lifecycle_and_heartbeat(
            raw_url,
            token,
            dpop,
            ca_pem,
            insecure,
            WsHeartbeatConfig::default(),
            on_lifecycle,
            on_push,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_lifecycle_and_heartbeat(
        raw_url: &str,
        token: &str,
        dpop: Arc<DPoPKey>,
        ca_pem: Option<Vec<u8>>,
        insecure: bool,
        heartbeat: WsHeartbeatConfig,
        on_lifecycle: LifecycleCallback,
        on_push: PushCallback,
    ) -> Result<Arc<Self>, RpcError> {
        let (url, htu) = Self::validate_url(raw_url)?;
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let shared = Arc::new(WsShared {
            url,
            htu,
            ca_pem,
            insecure,
            heartbeat,
            token: Mutex::new(token.to_string()),
            dpop,
            seq: AtomicU64::new(1),
            connected: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            last_error: Mutex::new(String::new()),
            scopes: Mutex::new(Vec::new()),
            cmd_tx,
            on_lifecycle,
            on_push,
        });

        let thread_shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("workstation-wss-actor".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("build wss tokio runtime");
                rt.block_on(run_ws_lifecycle(thread_shared, cmd_rx));
            })
            .map_err(|e| RpcError::new("THREAD_SPAWN", e.to_string()))?;

        Ok(Arc::new(Self { shared }))
    }

    pub(super) fn step_up_impl(
        &self,
        totp_code: &str,
        jwk: Value,
    ) -> Result<Vec<String>, RpcError> {
        let res = self.call(
            "auth.stepUp",
            json!({ "totpCode": totp_code, "jwk": jwk }),
            Duration::from_secs(15),
        )?;
        let token = res
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if token.is_empty() {
            return Err(RpcError::transport(
                "STEP_UP_FAILED",
                "EMPTY_STEP_UP_TOKEN",
                Value::Null,
            ));
        }
        self.set_token(&token);
        self.relogin_with_token(&token)
    }

    fn relogin_with_token(&self, token: &str) -> Result<Vec<String>, RpcError> {
        let proof = self.shared.dpop.proof("WS", &self.shared.htu);
        let v = self.call(
            "auth.login",
            json!({ "token": token, "dpop": proof, "htu": self.shared.htu }),
            Duration::from_secs(10),
        )?;
        let scopes: Vec<String> = v
            .get("scopes")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        *self.shared.scopes.lock().unwrap() = scopes.clone();
        Ok(scopes)
    }
}

impl WsClient {
    pub fn close(&self) {
        self.close_transport();
    }

    fn close_transport(&self) {
        if self.shared.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.shared.connected.store(false, Ordering::SeqCst);
        let _ = self.shared.cmd_tx.send(WsCmd::Close);
    }
}

impl Drop for WsClient {
    fn drop(&mut self) {
        self.close_transport();
    }
}

impl RpcTransport for WsClient {
    fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, RpcError> {
        if self.shared.closed.load(Ordering::SeqCst) {
            return Err(RpcError::transport("CLOSED", "CLIENT_CLOSED", Value::Null));
        }
        let id = format!("wss-{}", self.shared.seq.fetch_add(1, Ordering::SeqCst));
        let (tx, rx) = mpsc::channel();
        self.shared
            .cmd_tx
            .send(WsCmd::Call {
                id,
                method: method.to_string(),
                params,
                timeout,
                reply: tx,
            })
            .map_err(|_| RpcError::transport("CLOSED", "WSS_WORKER_EXITED", Value::Null))?;
        rx.recv_timeout(timeout + Duration::from_secs(2))
            .unwrap_or_else(|_| {
                Err(RpcError::transport(
                    "TIMEOUT",
                    "WSS_TIMEOUT_OR_DISCONNECTED",
                    json!({ "method": method }),
                ))
            })
    }

    fn is_connected(&self) -> bool {
        self.shared.connected.load(Ordering::SeqCst)
    }

    fn kind_label(&self) -> String {
        crate::ui_copy::transport_kind_label("wss").to_string()
    }

    fn endpoint_label(&self) -> String {
        self.shared.url.clone()
    }

    fn scopes(&self) -> Vec<String> {
        self.shared.scopes.lock().unwrap().clone()
    }

    fn set_token(&self, token: &str) {
        *self.shared.token.lock().unwrap() = token.to_string();
    }

    fn step_up(&self, totp_code: &str, jwk: Value) -> Result<Vec<String>, RpcError> {
        self.step_up_impl(totp_code, jwk)
    }

    fn last_error(&self) -> Option<String> {
        let e = self.shared.last_error.lock().unwrap().clone();
        if e.is_empty() { None } else { Some(e) }
    }

    fn close(&self) {
        self.close_transport();
    }
}

pub(super) fn derive_dpop_htu(ws_url: &str) -> Option<String> {
    let s = ws_url.trim();
    let (raw_scheme, rest) = s.split_once("://")?;
    let scheme = match raw_scheme.to_ascii_lowercase().as_str() {
        "ws" | "http" => "http",
        "wss" | "https" => "https",
        _ => return None,
    };
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty()
        || authority.contains('@')
        || authority.bytes().any(|b| b.is_ascii_whitespace())
    {
        return None;
    }
    let (host, port) = if authority.starts_with('[') {
        let close = authority.find(']')?;
        let host_part = &authority[..=close];
        if host_part.len() <= 2 {
            return None;
        }
        let after = &authority[close + 1..];
        let port = if after.is_empty() {
            None
        } else {
            let p_str = after.strip_prefix(':')?;
            if p_str.is_empty() {
                return None;
            }
            Some(p_str.parse::<u16>().ok()?)
        };
        (host_part.to_ascii_lowercase(), port)
    } else if let Some((h, p_str)) = authority.split_once(':') {
        if h.is_empty() || p_str.is_empty() || p_str.contains(':') {
            return None;
        }
        Some(p_str.parse::<u16>().ok()?).map(|p| (h.to_ascii_lowercase(), Some(p)))?
    } else {
        (authority.to_ascii_lowercase(), None)
    };
    let port = match (scheme, port) {
        ("http", Some(80)) | ("https", Some(443)) => None,
        (_, p) => p,
    };
    let path_and_more = &rest[auth_end..];
    let path_end = path_and_more
        .find(['?', '#'])
        .unwrap_or(path_and_more.len());
    let raw_path = &path_and_more[..path_end];
    let path = if raw_path.is_empty() { "/" } else { raw_path };
    if !path.starts_with('/') {
        return None;
    }
    match port {
        Some(p) => Some(format!("{scheme}://{host}:{p}{path}")),
        None => Some(format!("{scheme}://{host}{path}")),
    }
}

pub(super) struct PendingEntry {
    pub(super) tx: tokio::sync::oneshot::Sender<Result<Value, RpcError>>,
    pub(super) deadline: Instant,
    pub(super) method: String,
}

pub(super) async fn run_ws_lifecycle(
    shared: Arc<WsShared>,
    mut cmd_rx: tokio::sync::mpsc::UnboundedReceiver<WsCmd>,
) {
    let mut backoff = Duration::from_secs(1);
    while !shared.closed.load(Ordering::SeqCst) {
        if shared.is_connected_flag() {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(300)) => {}
                _ = wait_closed(&shared) => break,
            }
            continue;
        }
        if drain_cmd_fast(&mut cmd_rx, &shared) {
            break;
        }
        (shared.on_lifecycle)(ConnectionEvent::Connecting);
        let r = run_ws_session(&shared, &mut cmd_rx).await;
        let disconnect_reason = match r {
            Ok(()) => {
                backoff = Duration::from_secs(1);
                None
            }
            Err(raw_err) => {
                let token = shared.token.lock().unwrap().clone();
                let err = sanitize_connection_error(&raw_err, &token);
                if !shared.closed.load(Ordering::SeqCst) {
                    *shared.last_error.lock().unwrap() = err.clone();
                    (shared.on_lifecycle)(ConnectionEvent::Failed { error: err.clone() });
                }
                backoff = (backoff * 2).min(Duration::from_secs(10));
                Some(err)
            }
        };
        if shared.connected.swap(false, Ordering::SeqCst) && !shared.closed.load(Ordering::SeqCst) {
            (shared.on_lifecycle)(ConnectionEvent::Disconnected {
                reason: disconnect_reason,
            });
        }
        if shared.closed.load(Ordering::SeqCst) {
            break;
        }
        let sleep = tokio::time::sleep(backoff);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                _ = &mut sleep => break,
                cmd = cmd_rx.recv() => {
                    match cmd {
                        Some(WsCmd::Call { reply, method, .. }) => {
                            let _ = reply.send(Err(RpcError::transport(
                                "BRIDGE_UNAVAILABLE",
                                "WSS_RECONNECTING",
                                json!({ "method": method }),
                            )));
                        }
                        Some(WsCmd::Close) | None => {
                            drain_cmd_fast(&mut cmd_rx, &shared);
                            return;
                        }
                    }
                }
                _ = wait_closed(&shared) => {
                    drain_cmd_fast(&mut cmd_rx, &shared);
                    return;
                }
            }
        }
    }
    drain_cmd_fast(&mut cmd_rx, &shared);
}

pub(super) async fn wait_closed(shared: &WsShared) {
    while !shared.closed.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub(super) fn drain_cmd_fast(
    cmd_rx: &mut tokio::sync::mpsc::UnboundedReceiver<WsCmd>,
    shared: &WsShared,
) -> bool {
    while let Ok(cmd) = cmd_rx.try_recv() {
        match cmd {
            WsCmd::Call { reply, method, .. } => {
                let (code, reason) = if shared.closed.load(Ordering::SeqCst) {
                    ("CLOSED", "CLIENT_CLOSED")
                } else {
                    ("BRIDGE_UNAVAILABLE", "WSS_NOT_AUTHENTICATED")
                };
                let _ = reply.send(Err(RpcError::transport(
                    code,
                    reason,
                    json!({ "method": method }),
                )));
            }
            WsCmd::Close => return true,
        }
    }
    false
}

impl WsShared {
    fn is_connected_flag(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }
}

pub(super) async fn run_ws_session(
    shared: &Arc<WsShared>,
    cmd_rx: &mut tokio::sync::mpsc::UnboundedReceiver<WsCmd>,
) -> Result<(), String> {
    let connector = build_tls_connector(shared)?;
    let (ws, _resp) = tokio::select! {
        res = tokio_tungstenite::connect_async_tls_with_config(
            shared.url.clone(),
            None,
            false,
            connector,
        ) => {
            res.map_err(|e| format!("WSS dial failed: {e}"))?
        }
        _ = wait_closed(shared) => {
            return Err("client closed".to_string());
        }
    };

    run_authenticated_session(shared, ws, cmd_rx).await
}

pub(super) async fn run_authenticated_session<S, E>(
    shared: &Arc<WsShared>,
    ws: S,
    cmd_rx: &mut tokio::sync::mpsc::UnboundedReceiver<WsCmd>,
) -> Result<(), String>
where
    S: futures_util::Stream<Item = Result<tokio_tungstenite::tungstenite::Message, E>>
        + futures_util::Sink<tokio_tungstenite::tungstenite::Message, Error = E>
        + Unpin,
    E: std::fmt::Display,
{
    run_authenticated_session_with_auth_timeout(shared, ws, cmd_rx, Duration::from_secs(12)).await
}

pub(super) async fn run_authenticated_session_with_auth_timeout<S, E>(
    shared: &Arc<WsShared>,
    ws: S,
    cmd_rx: &mut tokio::sync::mpsc::UnboundedReceiver<WsCmd>,
    auth_timeout: Duration,
) -> Result<(), String>
where
    S: futures_util::Stream<Item = Result<tokio_tungstenite::tungstenite::Message, E>>
        + futures_util::Sink<tokio_tungstenite::tungstenite::Message, Error = E>
        + Unpin,
    E: std::fmt::Display,
{
    use tokio_tungstenite::tungstenite::Message;

    let (mut sink, mut stream) = ws.split();
    let mut pending: HashMap<String, PendingEntry> = HashMap::new();

    let token = shared.token.lock().unwrap().clone();
    let login_id = "nsh-auth-initial".to_string();
    let login_frame = json!({
        "id": login_id,
        "method": "auth.login",
        "params": { "token": token, "dpop": shared.dpop.proof("WS", &shared.htu), "htu": shared.htu },
    })
    .to_string();
    sink.send(Message::Text(login_frame.into()))
        .await
        .map_err(|e| format!("auth.login send failed: {e}"))?;

    let auth_deadline = tokio::time::Instant::now() + auth_timeout;
    let authed_scopes: Vec<String> = loop {
        tokio::select! {
            msg = stream.next() => {
                let msg = msg.ok_or_else(|| "WSS closed during auth".to_string())?.map_err(|e| e.to_string())?;
                match msg {
                    Message::Text(text) => {
                        if let Some(v) = parse_ws_text(&text)
                            && v.get("id").and_then(Value::as_str) == Some(login_id.as_str())
                        {
                            if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                                return Err(format!("WSS auth.login failed: {err}"));
                            }
                            let result = v.get("result").cloned().unwrap_or(json!({}));
                            let scopes: Vec<String> = result
                                .get("scopes")
                                .and_then(Value::as_array)
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(Value::as_str)
                                        .map(str::to_string)
                                        .collect()
                                })
                                .unwrap_or_default();
                            *shared.scopes.lock().unwrap() = scopes.clone();
                            break scopes;
                        }
                    }
                    Message::Ping(p) => {
                        sink.send(Message::Pong(p)).await.ok();
                    }
                    _ => {}
                }
            }
            _ = tokio::time::sleep_until(auth_deadline) => {
                return Err("WSS auth.login timeout".to_string());
            }
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(WsCmd::Call { reply, method, .. }) => {
                        let _ = reply.send(Err(RpcError::transport(
                            "BRIDGE_UNAVAILABLE",
                            "WSS_AUTHENTICATING",
                            json!({ "method": method }),
                        )));
                    }
                    Some(WsCmd::Close) | None => {
                        let _ = sink.send(Message::Close(None)).await;
                        return Err("client closed during auth".to_string());
                    }
                }
            }
        }
    };

    if shared.closed.load(Ordering::SeqCst) {
        let _ = reply_close_frame(&mut sink).await;
        return Err("client closed".to_string());
    }

    shared.connected.store(true, Ordering::SeqCst);
    shared.last_error.lock().unwrap().clear();
    (shared.on_lifecycle)(ConnectionEvent::Connected {
        scopes: authed_scopes,
    });

    let ping_every = shared
        .heartbeat
        .ping_interval
        .max(Duration::from_millis(20));
    let pong_timeout = shared.heartbeat.pong_timeout.max(Duration::from_millis(20));
    let mut ping_interval =
        tokio::time::interval_at(tokio::time::Instant::now() + ping_every, ping_every);
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let sweep_every = Duration::from_millis(500)
        .min(pong_timeout / 2)
        .max(Duration::from_millis(10));
    let mut sweep_interval = tokio::time::interval(sweep_every);
    let mut awaiting_pong_since: Option<Instant> = None;

    let result: Result<(), String> = loop {
        tokio::select! {
            msg = stream.next() => {
                let Some(msg) = msg else { break Err("WSS EOF".to_string()); };
                let msg = match msg { Ok(m) => m, Err(e) => break Err(e.to_string()) };
                match msg {
                    Message::Text(text) => {
                        if let Some(v) = parse_ws_text(&text) {
                            handle_ws_value(shared, &v, &mut pending);
                        }
                    }
                    Message::Ping(p) => {
                        if sink.send(Message::Pong(p)).await.is_err() {
                            break Err("WSS pong write failed".to_string());
                        }
                    }
                    Message::Pong(_) => {
                        awaiting_pong_since = None;
                    }
                    Message::Close(_) => break Err("WSS close frame".to_string()),
                    _ => {}
                }
            }
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else { break Err("command channel closed".to_string()); };
                match cmd {
                    WsCmd::Call { id, method, params, timeout, reply } => {
                        if shared.closed.load(Ordering::SeqCst) {
                            let _ = reply.send(Err(RpcError::transport(
                                "CLOSED",
                                "CLIENT_CLOSED",
                                Value::Null,
                            )));
                            break Err("client closed".to_string());
                        }
                        let (otx, orx) = tokio::sync::oneshot::channel();
                        pending.insert(id.clone(), PendingEntry {
                            tx: otx,
                            deadline: Instant::now() + timeout,
                            method: method.clone(),
                        });
                        tokio::spawn(async move {
                            if let Ok(res) = orx.await {
                                let _ = reply.send(res);
                            }
                        });
                        let frame = json!({ "id": id, "method": method, "params": params }).to_string();
                        if sink.send(Message::Text(frame.into())).await.is_err() {
                            if let Some(p) = pending.remove(&id) {
                                let _ = p.tx.send(Err(RpcError::transport(
                                    "BRIDGE_WRITE_FAILED",
                                    "WSS_SEND_FAILED",
                                    Value::Null,
                                )));
                            }
                            break Err("WSS write failed".to_string());
                        }
                    }
                    WsCmd::Close => {
                        let _ = reply_close_frame(&mut sink).await;
                        break Err("client closed".to_string());
                    }
                }
            }
            _ = ping_interval.tick() => {
                if awaiting_pong_since.is_some() {
                    let _ = reply_close_frame(&mut sink).await;
                    break Err("WSS heartbeat pong timeout".to_string());
                }
                if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break Err("WSS ping failed".to_string());
                }
                awaiting_pong_since = Some(Instant::now());
            }
            _ = sweep_interval.tick() => {
                if let Some(since) = awaiting_pong_since
                    && since.elapsed() >= pong_timeout
                {
                    let _ = reply_close_frame(&mut sink).await;
                    break Err("WSS heartbeat pong timeout".to_string());
                }
                let now = Instant::now();
                let expired: Vec<String> = pending
                    .iter()
                    .filter(|(_, p)| now >= p.deadline)
                    .map(|(k, _)| k.clone())
                    .collect();
                for id in expired {
                    if let Some(p) = pending.remove(&id) {
                        let _ = p.tx.send(Err(RpcError::transport(
                            "TIMEOUT",
                            "REQUEST_TIMEOUT",
                            json!({ "method": p.method }),
                        )));
                    }
                }
            }
        }
    };

    for (_, p) in pending.drain() {
        let _ = p.tx.send(Err(RpcError::transport(
            "DISCONNECTED",
            "WSS_DISCONNECTED",
            Value::Null,
        )));
    }
    result
}

pub(super) fn parse_ws_text(text: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text).ok()
}

pub(super) async fn reply_close_frame<S, E>(sink: &mut S) -> bool
where
    S: futures_util::Sink<tokio_tungstenite::tungstenite::Message, Error = E> + Unpin,
{
    use tokio_tungstenite::tungstenite::Message;
    sink.send(Message::Close(None)).await.is_ok()
}

pub(super) fn handle_ws_value(
    shared: &Arc<WsShared>,
    v: &Value,
    pending: &mut HashMap<String, PendingEntry>,
) {
    match parse_incoming_frame(v) {
        Some(IncomingFrame::Response { id, outcome }) => {
            if let Some(p) = pending.remove(&id) {
                let _ = p.tx.send(outcome);
            }
        }
        Some(IncomingFrame::Push { channel, data }) => {
            (shared.on_push)(channel, data);
        }
        None => {}
    }
}

pub(super) fn build_tls_connector(
    shared: &WsShared,
) -> Result<Option<tokio_tungstenite::Connector>, String> {
    use rustls::pki_types::pem::PemObject;
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    if shared.url.starts_with("ws://") {
        return Ok(None);
    }
    if !shared.insecure && shared.ca_pem.as_ref().map(|c| c.is_empty()).unwrap_or(true) {
        return Ok(None);
    }
    let builder = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
    .map_err(|e| e.to_string())?;

    let config = if shared.insecure {
        builder
            .dangerous()
            .with_custom_certificate_verifier(std::sync::Arc::new(InsecureVerifier))
            .with_no_client_auth()
    } else {
        let mut roots = rustls::RootCertStore::empty();
        if let Some(pem) = &shared.ca_pem {
            for cert in rustls::pki_types::CertificateDer::pem_slice_iter(pem) {
                let cert = cert.map_err(|e| format!("CA_PEM_PARSE_ERROR: {e}"))?;
                roots
                    .add(cert)
                    .map_err(|e| format!("INVALID_CA_CERT: {e}"))?;
            }
        }
        builder.with_root_certificates(roots).with_no_client_auth()
    };
    Ok(Some(tokio_tungstenite::Connector::Rustls(
        std::sync::Arc::new(config),
    )))
}

#[derive(Debug)]
pub(super) struct InsecureVerifier;

impl rustls::client::danger::ServerCertVerifier for InsecureVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        use rustls::SignatureScheme::*;
        vec![
            ECDSA_NISTP256_SHA256,
            ECDSA_NISTP384_SHA384,
            ECDSA_NISTP521_SHA512,
            ED25519,
            RSA_PSS_SHA256,
            RSA_PSS_SHA384,
            RSA_PSS_SHA512,
            RSA_PKCS1_SHA256,
            RSA_PKCS1_SHA384,
            RSA_PKCS1_SHA512,
        ]
    }
}
