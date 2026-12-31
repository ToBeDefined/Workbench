use crate::drivers;
use crate::gitlab::GitlabClient;
use crate::hub::{Hub, has_scope};
use crate::ndjson::{NdjsonReader, response_err, response_err_rpc, response_ok, write_json_line};
use crate::read_model;
use crate::store::Store;
use crate::supervisor::Supervisor;
use crate::types::*;
use crate::{AppState, ServerConfig};
use futures::{SinkExt, StreamExt};
use parking_lot::Mutex as StdMutex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

pub struct ServerHandle {
    pub state: Arc<AppState>,
    pub local_addr: Arc<std::sync::Mutex<Option<SocketAddr>>>,
    join_handles: Vec<tokio::task::JoinHandle<()>>,
}

impl ServerHandle {
    pub async fn shutdown(mut self) {
        let _ = self.state.shutdown_tx.send(true);
        self.state.shutdown().await;
        for h in self.join_handles.drain(..) {
            let _ = tokio::time::timeout(Duration::from_secs(3), h).await;
        }
    }
}

pub enum BoxedIo {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::server::TlsStream<TcpStream>>),
}

impl AsyncRead for BoxedIo {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            BoxedIo::Plain(s) => Pin::new(s).poll_read(cx, buf),
            BoxedIo::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for BoxedIo {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            BoxedIo::Plain(s) => Pin::new(s).poll_write(cx, data),
            BoxedIo::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, data),
        }
    }
    fn poll_flush(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            BoxedIo::Plain(s) => Pin::new(s).poll_flush(cx),
            BoxedIo::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            BoxedIo::Plain(s) => Pin::new(s).poll_shutdown(cx),
            BoxedIo::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

trait WireRead: Send {
    fn recv_value(
        &mut self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<Option<Value>>> + Send + '_>>;
}

trait WireWrite: Send {
    fn send_value(
        &mut self,
        v: Value,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>>;
}

struct NdjsonR<R> {
    reader: NdjsonReader<tokio::io::ReadHalf<R>>,
}
struct NdjsonW<W> {
    w: tokio::io::WriteHalf<W>,
}

impl<R: AsyncRead + Unpin> NdjsonR<R> {
    fn new(r: tokio::io::ReadHalf<R>) -> Self {
        Self {
            reader: NdjsonReader::new(r),
        }
    }
}

impl<R: AsyncRead + Unpin + Send> WireRead for NdjsonR<R> {
    fn recv_value(
        &mut self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<Option<Value>>> + Send + '_>> {
        Box::pin(async move { self.reader.next_value().await })
    }
}

impl<W: AsyncWrite + Unpin + Send> WireWrite for NdjsonW<W> {
    fn send_value(
        &mut self,
        v: Value,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move { write_json_line(&mut self.w, &v).await })
    }
}

type WsStream = tokio_tungstenite::WebSocketStream<BoxedIo>;
type WsSplitR = futures::stream::SplitStream<WsStream>;
type WsSplitW = futures::stream::SplitSink<WsStream, Message>;

struct WsR {
    r: WsSplitR,
}
struct WsW {
    w: WsSplitW,
}

impl WireRead for WsR {
    fn recv_value(
        &mut self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<Option<Value>>> + Send + '_>> {
        Box::pin(async move {
            while let Some(msg) = self.r.next().await {
                let m = msg?;
                match m {
                    Message::Text(t) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&t) {
                            return Ok(Some(v));
                        }
                    }
                    Message::Binary(b) => {
                        if let Ok(v) = serde_json::from_slice::<Value>(&b) {
                            return Ok(Some(v));
                        }
                    }
                    Message::Close(_) => return Ok(None),
                    Message::Ping(_) | Message::Pong(_) => continue,
                    _ => continue,
                }
            }
            Ok(None)
        })
    }
}

impl WireWrite for WsW {
    fn send_value(
        &mut self,
        v: Value,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            let s = serde_json::to_string(&v)?;
            self.w.send(Message::Text(s.into())).await?;
            Ok(())
        })
    }
}

struct EventSubState {
    last_seq: i64,
    /// While `Some(buf)`, initial DB catchup is still running; the live forwarder
    /// buffers matching events here instead of advancing `last_seq` or sending out
    /// of order. Once catchup finishes and `buf` is drained, this becomes `None`.
    pending: Option<Vec<(i64, Value)>>,
}

impl EventSubState {
    fn new_buffering(after_seq: i64) -> Arc<StdMutex<Self>> {
        Arc::new(StdMutex::new(Self {
            last_seq: after_seq,
            pending: Some(Vec::new()),
        }))
    }

    fn new_inactive() -> Arc<StdMutex<Self>> {
        Arc::new(StdMutex::new(Self {
            last_seq: 0,
            pending: None,
        }))
    }
}

struct SubSpec {
    channel: String,
    kind: String, // "events" | "topic"
    topic: String,
    task_id: Option<String>,
    ev_state: Arc<StdMutex<EventSubState>>,
}

pub async fn start_server(config: ServerConfig) -> anyhow::Result<ServerHandle> {
    std::fs::create_dir_all(&config.home)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&config.home, std::fs::Permissions::from_mode(0o700));
    }
    if let Some(sock_parent) = config.socket_path.parent() {
        std::fs::create_dir_all(sock_parent).ok();
    }
    if config.socket_path.exists() && UnixStream::connect(&config.socket_path).await.is_ok() {
        return Err(anyhow::anyhow!(
            "another server is already listening at {}",
            config.socket_path.display()
        ));
    }

    let hub = Arc::new(Hub::new());
    let db = crate::db::Db::open(&config.home.join("workstation-server.db")).await?;
    let store = Store::new(db, hub.clone());
    store.reconcile_leases().await.ok();
    if let Err(e) = store.recover_after_restart().await {
        eprintln!(
            "[workstation-server] recover_after_restart warning: {}",
            e.message
        );
    }
    if let Err(e) = store.seed_builtin_templates().await {
        eprintln!(
            "[workstation-server] seed_builtin_templates warning: {}",
            e.message
        );
    }

    let supervisor = Arc::new(Supervisor::new(config.home.clone(), config.omp_bin.clone()));
    for tid in store.list_local_trusted_task_ids().await {
        supervisor.authorize_local_task(&tid);
    }
    let gitlab = GitlabClient::from_env().with_runtime(store.clone(), config.home.clone());
    let auth = crate::auth::AuthManager::load_or_init(store.clone(), &config.home);
    let (shutdown_tx, _) = watch::channel(false);

    let state = Arc::new(AppState {
        config: config.clone(),
        store,
        hub,
        supervisor,
        gitlab,
        auth,
        started_at: now_ms(),
        shutdown_tx,
    });
    state.spawn_maintenance();

    if config.socket_path.exists() {
        if UnixStream::connect(&config.socket_path).await.is_ok() {
            return Err(anyhow::anyhow!(
                "another server is already listening at {}",
                config.socket_path.display()
            ));
        }
        let _ = std::fs::remove_file(&config.socket_path);
    }
    let uds = UnixListener::bind(&config.socket_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ =
            std::fs::set_permissions(&config.socket_path, std::fs::Permissions::from_mode(0o600));
    }

    let mut joins = Vec::new();
    {
        let st = state.clone();
        let mut srx = st.shutdown_tx.subscribe();
        let h = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = crate::wait_for_true(&mut srx) => { break; }
                    accept = uds.accept() => {
                        match accept {
                            Ok((stream, _)) => {
                                let st_c = st.clone();
                                tokio::spawn(async move {
                                    let (r, w) = tokio::io::split(stream);
                                    run_session(st_c, NdjsonR::new(r), NdjsonW { w },
                                        vec!["local:all".into(), "local:control".into()], true, "principal-local-uds".into(), "uds".into()).await;
                                });
                            }
                            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                        }
                    }
                }
            }
        });
        joins.push(h);
    }

    let local_addr = Arc::new(std::sync::Mutex::new(None));
    if let Some(bind) = &config.wss_bind {
        let is_loopback = bind.starts_with("127.0.0.1:")
            || bind.starts_with("[::1]:")
            || bind.starts_with("localhost:");
        let has_tls = config.tls_cert.is_some() && config.tls_key.is_some();
        if !is_loopback && (!has_tls || !config.remote_enabled) {
            return Err(anyhow::anyhow!(
                "refusing non-loopback bind: requires both TLS cert/key and remote_enabled=true (fail-closed)"
            ));
        }
        if is_loopback && !has_tls && !config.wss_plain_loopback {
            return Err(anyhow::anyhow!(
                "refusing plain loopback WS because wss_plain_loopback=false (pass TLS or enable explicitly)"
            ));
        }
        let listener = TcpListener::bind(bind).await?;
        let actual = listener.local_addr()?;
        *local_addr.lock().unwrap() = Some(actual);

        let acceptor = if has_tls {
            let certs = load_certs(config.tls_cert.as_ref().unwrap())?;
            let key = load_key(config.tls_key.as_ref().unwrap())?;
            #[allow(deprecated)]
            let sc = rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(certs, key)?;
            Some(tokio_rustls::TlsAcceptor::from(Arc::new(sc)))
        } else {
            None
        };

        let st = state.clone();
        let mut srx = st.shutdown_tx.subscribe();
        let la = local_addr.clone();
        let h = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = crate::wait_for_true(&mut srx) => { break; }
                    accept = listener.accept() => {
                        let Ok((tcp, peer)) = accept else { continue };
                        let st_c = st.clone();
                        let acc = acceptor.clone();
                        let la_c = la.clone();
                        tokio::spawn(async move {
                            let bound_str = la_c.lock().unwrap().map(|a| a.to_string()).unwrap_or_default();
                            handle_ws_tcp(st_c, tcp, acc, peer, bound_str).await;
                        });
                    }
                }
            }
        });
        joins.push(h);
    }

    Ok(ServerHandle {
        state,
        local_addr,
        join_handles: joins,
    })
}

fn load_certs(p: &Path) -> anyhow::Result<Vec<rustls::pki_types::CertificateDer<'static>>> {
    let f = std::fs::File::open(p)?;
    let mut rd = std::io::BufReader::new(f);
    Ok(rustls_pemfile::certs(&mut rd).collect::<Result<Vec<_>, _>>()?)
}

fn load_key(p: &Path) -> anyhow::Result<rustls::pki_types::PrivateKeyDer<'static>> {
    let f = std::fs::File::open(p)?;
    let mut rd = std::io::BufReader::new(f);
    rustls_pemfile::private_key(&mut rd)?.ok_or_else(|| anyhow::anyhow!("no private key found"))
}

fn split_origin_and_path(normalized_uri: &str) -> Option<(&str, &str)> {
    let pos = normalized_uri.find("://")?;
    let after = &normalized_uri[pos + 3..];
    let slash = after.find('/')?;
    let split_idx = pos + 3 + slash;
    Some((&normalized_uri[..split_idx], &normalized_uri[split_idx..]))
}

fn derive_expected_htu(
    public_base_url: Option<&str>,
    is_tls: bool,
    host_header: Option<&str>,
    bound_addr: &str,
    req_path: &str,
) -> Option<String> {
    let clean_path = req_path
        .split(['?', '#'])
        .next()
        .filter(|p| !p.is_empty() && p.starts_with('/'))
        .unwrap_or("/");

    if let Some(base) = public_base_url.map(str::trim).filter(|s| !s.is_empty()) {
        let norm_base = crate::auth::normalize_htu(base)?;
        if let Some((scheme_host, base_path)) = split_origin_and_path(&norm_base) {
            if base_path == "/" {
                return crate::auth::normalize_htu(&format!("{scheme_host}{clean_path}"));
            }
            return Some(norm_base);
        }
        return Some(norm_base);
    }

    let scheme = if is_tls { "https" } else { "http" };
    let host = host_header
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(bound_addr);
    if host.is_empty() {
        return None;
    }
    crate::auth::normalize_htu(&format!("{scheme}://{host}{clean_path}"))
}

async fn handle_ws_auth_login(
    state: &Arc<AppState>,
    peer: &str,
    params: &Value,
    expected_htu: Option<&str>,
) -> Result<(Vec<String>, String), (&'static str, &'static str, &'static str)> {
    let token = params.get("token").and_then(Value::as_str).unwrap_or("");
    let proof = params.get("dpop").and_then(Value::as_str).unwrap_or("");
    let rate_key = peer.strip_prefix("ws:").unwrap_or(peer);
    if state.auth.is_ip_locked(rate_key) {
        return Err(("RATE_LIMITED", "too many failed auth attempts", "locked"));
    }
    let Some(expected_htu) = expected_htu else {
        state.auth.record_auth_failure(rate_key);
        return Err((
            "UNAUTHENTICATED",
            "invalid token or DPoP proof",
            "bad_credentials",
        ));
    };
    if let Some((sc, pid, Some(expected_jkt))) = state.auth.verify_token(token).await
        && !proof.is_empty()
        && let Ok(jwk) = state.auth.dpop_verify(proof, "WS", expected_htu).await
        && crate::auth::constant_time_eq(
            crate::auth::jwk_thumbprint(&jwk).as_bytes(),
            expected_jkt.as_bytes(),
        )
    {
        state.auth.record_auth_success(rate_key);
        return Ok((sc, pid));
    }
    state.auth.record_auth_failure(rate_key);
    Err((
        "UNAUTHENTICATED",
        "invalid token or DPoP proof",
        "bad_credentials",
    ))
}

async fn handle_auth_step_up(
    state: &Arc<AppState>,
    params: &Value,
    auth: &ConnAuth,
) -> RpcResult<Value> {
    if auth.peer == "uds" {
        // Local step-up returns elevated token bound to optional jwk
        return state
            .auth
            .create_token(
                "stepup",
                vec!["gate:resolve".into(), "gate:resolve:elevated".into()],
                Some(5 * 60_000),
                params.get("jwk").cloned(),
                "step_up",
            )
            .await;
    }
    need_scope(auth, "gate:resolve")?;
    let ip_key = auth.peer.strip_prefix("ws:").unwrap_or(&auth.peer);
    let principal_key = format!("stepup:{}", auth.principal);
    if state.auth.is_ip_locked(ip_key) || state.auth.is_ip_locked(&principal_key) {
        return Err(
            RpcError::new("RATE_LIMITED", "too many failed step-up attempts").with_reason("locked"),
        );
    }
    let code = params.get("totpCode").and_then(Value::as_str).unwrap_or("");
    let secret = state.config.totp_secret_hex.as_deref().ok_or_else(|| {
        RpcError::new(
            "STEP_UP_UNAVAILABLE",
            "TOTP step-up secret not configured on server",
        )
    })?;
    if !state.auth.verify_totp(secret, code) {
        state.auth.record_auth_failure(ip_key);
        state.auth.record_auth_failure(&principal_key);
        return Err(RpcError::forbidden("invalid or replayed TOTP code"));
    }
    state.auth.record_auth_success(ip_key);
    state.auth.record_auth_success(&principal_key);
    state
        .auth
        .create_token(
            &format!("stepup:{}", auth.principal),
            vec!["gate:resolve".into(), "gate:resolve:elevated".into()],
            Some(5 * 60_000),
            params.get("jwk").cloned(),
            "step_up",
        )
        .await
}

async fn handle_ws_tcp(
    state: Arc<AppState>,
    tcp: TcpStream,
    acceptor: Option<tokio_rustls::TlsAcceptor>,
    peer: SocketAddr,
    bound_addr: String,
) {
    let peer_ip = peer.ip().to_string();
    if state.auth.is_ip_locked(&peer_ip) {
        return;
    }
    let is_tls = acceptor.is_some();
    let bio = if let Some(acc) = acceptor {
        match acc.accept(tcp).await {
            Ok(tls) => BoxedIo::Tls(Box::new(tls)),
            Err(_) => return,
        }
    } else {
        BoxedIo::Plain(tcp)
    };

    let state2 = state.clone();
    let captured_host: Arc<StdMutex<Option<String>>> = Arc::new(StdMutex::new(None));
    let captured_path: Arc<StdMutex<String>> = Arc::new(StdMutex::new("/".to_string()));
    let host_slot = captured_host.clone();
    let path_slot = captured_path.clone();
    let res = tokio::time::timeout(
        Duration::from_secs(10),
        tokio_tungstenite::accept_hdr_async(
            bio,
            move |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                  resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                if let Some(h) = req
                    .headers()
                    .get("host")
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    *host_slot.lock() = Some(h.to_string());
                }
                let p = req.uri().path();
                if !p.is_empty() {
                    *path_slot.lock() = p.to_string();
                }
                Ok(resp)
            },
        ),
    )
    .await;

    let Ok(Ok(ws)) = res else { return };

    let host_hdr = captured_host.lock().clone();
    let req_path = captured_path.lock().clone();
    let expected_htu = derive_expected_htu(
        state2.config.public_base_url.as_deref(),
        is_tls,
        host_hdr.as_deref(),
        &bound_addr,
        &req_path,
    );

    // Authenticate after HTTP upgrade via first message (keeps single universal ACP/WS wire) OR header pre-check:
    // For stronger security we require headers OR immediate first-message auth within 5s; run session with unauthenticated until auth RPC:
    let (w, r) = ws.split();
    run_session_with_mode(
        state2,
        WsR { r },
        WsW { w },
        vec![],
        false,
        "pending-auth".into(),
        format!("ws:{}", peer_ip),
        true,
        expected_htu,
    )
    .await;
}

async fn run_session<R: WireRead + 'static, W: WireWrite + 'static>(
    state: Arc<AppState>,
    r: R,
    w: W,
    scopes: Vec<String>,
    full: bool,
    principal: String,
    peer: String,
) {
    run_session_with_mode(state, r, w, scopes, full, principal, peer, false, None).await;
}

#[allow(clippy::too_many_arguments)]
async fn run_session_with_mode<R: WireRead + 'static, W: WireWrite + 'static>(
    state: Arc<AppState>,
    mut r: R,
    mut w: W,
    mut scopes: Vec<String>,
    mut full: bool,
    mut principal: String,
    peer: String,
    require_auth_first: bool,
    expected_htu: Option<String>,
) {
    if *state.shutdown_tx.borrow() {
        return;
    }

    let (out_tx, mut out_rx) = mpsc::channel::<Value>(512);
    let mut writer_task = tokio::spawn(async move {
        while let Some(v) = out_rx.recv().await {
            if w.send_value(v).await.is_err() {
                break;
            }
        }
    });

    let client_id = state.hub.register(
        out_tx.clone(),
        scopes.clone(),
        principal.clone(),
        peer.clone(),
        full,
    );
    let subs: Arc<StdMutex<HashMap<String, SubSpec>>> = Arc::new(StdMutex::new(HashMap::new()));
    let (stop_tx, stop_rx) = watch::channel(false);

    // Subscription forwarder
    {
        let subs_c = subs.clone();
        let out_c = out_tx.clone();
        let mut ev_rx = state.hub.event_tx.subscribe();
        let mut push_rx = state.hub.push_tx.subscribe();
        let mut stop_c = stop_rx.clone();
        tokio::spawn(async move {
            'fwd: loop {
                tokio::select! {
                    _ = crate::wait_for_true(&mut stop_c) => { break; }
                    ev_res = ev_rx.recv() => {
                        let Ok(ev) = ev_res else { continue };
                        let data = json!({
                            "seq": ev.seq, "taskSeq": ev.task_seq, "taskId": ev.task_id, "runId": ev.run_id,
                            "type": ev.kind, "kind": ev.kind, "eventType": ev.kind, "ts": ev.ts, "payload": ev.payload
                        });
                        let targets: Vec<(String, Arc<StdMutex<EventSubState>>)> = {
                            let map = subs_c.lock();
                            map.values().filter(|s| s.kind == "events" && s.task_id.as_ref().map(|t| t == ev.task_id.as_ref().unwrap_or(&String::new())).unwrap_or(true)).map(|s| (s.channel.clone(), s.ev_state.clone())).collect()
                        };
                        let mut to_send: Vec<Value> = Vec::new();
                        for (ch, st) in targets {
                            let mut guard = st.lock();
                            let last = guard.last_seq;
                            if let Some(ref mut pending) = guard.pending {
                                if ev.seq > last {
                                    pending.push((ev.seq, data.clone()));
                                }
                            } else if ev.seq > last {
                                guard.last_seq = ev.seq;
                                to_send.push(crate::ndjson::notification(&ch, data.clone()));
                            }
                        }
                        for frame in to_send {
                            tokio::select! {
                                _ = crate::wait_for_true(&mut stop_c) => { break 'fwd; }
                                res = out_c.send(frame) => { if res.is_err() { break 'fwd; } }
                            }
                        }
                    }
                    push_res = push_rx.recv() => {
                        let Ok((topic, mut data)) = push_res else { continue };
                        let channels: Vec<String> = {
                            let map = subs_c.lock();
                            map.values().filter(|s| s.kind == "topic" && (s.topic == topic || s.topic == "*")).map(|s| s.channel.clone()).collect()
                        };
                        if !channels.is_empty() {
                            if let Some(obj) = data.as_object_mut() {
                                obj.entry("_topic".to_string()).or_insert_with(|| Value::String(topic.clone()));
                            }
                            for ch in channels {
                                let _ = out_c.try_send(crate::ndjson::notification(&ch, data.clone()));
                            }
                        }
                    }
                }
            }
        });
    }

    let mut authed_ok = !require_auth_first;
    if !require_auth_first {
        authed_ok = true;
    }

    loop {
        tokio::select! {
            _ = stop_rx_changed_or_shutdown(&state) => {
                break;
            }
            incoming = r.recv_value() => {
                let Ok(Some(val)) = incoming else { break };
                let id = val.get("id").cloned().unwrap_or(Value::Null);
                let method = val.get("method").or_else(|| val.get("cmd")).and_then(Value::as_str).unwrap_or("").to_string();
                let params = val.get("params").or_else(|| val.get("data")).cloned().unwrap_or_else(|| json!({}));

                if method == "auth.login" || method == "auth.dpopLogin" {
                    // Header-less first-message token login over WS: server-derived expected_htu and JWK-bound DPoP proof required
                    match handle_ws_auth_login(&state, &peer, &params, expected_htu.as_deref()).await
                    {
                        Ok((sc, pid)) => {
                            scopes = sc;
                            full = false;
                            principal = pid;
                            authed_ok = true;
                            let _ = out_tx
                                .send(response_ok(
                                    &id,
                                    json!({ "ok": true, "principalId": principal, "scopes": scopes }),
                                ))
                                .await;
                        }
                        Err((code, msg, reason)) => {
                            let _ = out_tx
                                .send(response_err(&id, code, msg, Some(reason), false))
                                .await;
                        }
                    }
                    continue;
                }

                if require_auth_first && !authed_ok {
                    let _ = out_tx.send(response_err(&id, "UNAUTHENTICATED", "authenticate via auth.login first", Some("login_required"), false)).await;
                    continue;
                }

                // Bridge-local methods handled natively (always scoped by caller's real ConnAuth)
                if method.starts_with("bridge.") || method == "subscription.unsubscribe" || method == "rpc.unsubscribe" || method == "unsubscribe" {
                    let caller_auth = ConnAuth { scopes: scopes.clone(), full, principal: principal.clone(), peer: peer.clone() };
                    let res = handle_bridge_local(&state, &subs, &out_tx, &method, params, &caller_auth).await;
                    match res {
                        Ok(v) => { let _ = out_tx.send(response_ok(&id, v)).await; }
                        Err(e) => { let _ = out_tx.send(response_err_rpc(&id, &e)).await; }
                    }
                    continue;
                }

                if method.ends_with(".subscribe") && method != "events.subscribe" {
                    // Generic topic or RPC subscription handled by server natively (returns subscriptionId)
                    let p = params.clone();
                    let caller_auth = ConnAuth { scopes: scopes.clone(), full, principal: principal.clone(), peer: peer.clone() };
                    let res = handle_generic_subscribe(&state, &subs, &id, method.as_str(), p, &out_tx, &caller_auth).await;
                    match res {
                        Ok(v) => { let _ = out_tx.send(response_ok(&id, v)).await; }
                        Err(e) => { let _ = out_tx.send(response_err_rpc(&id, &e)).await; }
                    }
                    continue;
                }

                let st_c = state.clone();
                let ot_c = out_tx.clone();
                let scopes_c = scopes.clone();
                let principal_c = principal.clone();
                let peer_c = peer.clone();
                tokio::spawn(async move {
                    let auth = ConnAuth { scopes: scopes_c, full, principal: principal_c, peer: peer_c };
                    match invoke_method(&st_c, &method, params, &auth).await {
                        Ok(v) => { let _ = ot_c.send(response_ok(&id, v)).await; }
                        Err(e) => { let _ = ot_c.send(response_err_rpc(&id, &e)).await; }
                    }
                });
            }
        }
    }

    let _ = stop_tx.send(true);
    state.hub.unregister(client_id);
    drop(out_tx);
    let _ = tokio::time::timeout(Duration::from_secs(2), &mut writer_task).await;
    writer_task.abort();
}

async fn stop_rx_changed_or_shutdown(state: &Arc<AppState>) {
    let mut rx = state.shutdown_tx.subscribe();
    let _ = rx.wait_for(|&v| v).await;
}

#[derive(Clone)]
pub struct ConnAuth {
    pub scopes: Vec<String>,
    pub full: bool,
    pub principal: String,
    pub peer: String,
}

fn need_scope(auth: &ConnAuth, scope: &str) -> RpcResult<()> {
    if has_scope(&auth.scopes, auth.full, scope) {
        Ok(())
    } else {
        Err(
            RpcError::forbidden(format!("missing required scope '{}'", scope))
                .with_reason("scope_missing"),
        )
    }
}

pub async fn invoke_method(
    state: &Arc<AppState>,
    method: &str,
    params: Value,
    auth: &ConnAuth,
) -> RpcResult<Value> {
    match method {
        "system.health" | "server.info" => {
            need_scope(auth, "local:read")?;
            let db_stats = state.store.db_stats().await;
            let mut resp = json!({
                "ok": true, "engine": "rust-workstation-server", "version": env!("CARGO_PKG_VERSION"), "pid": std::process::id(),
                "protocolVersion": 1, "uptimeMs": now_ms() - state.started_at, "connectedClients": state.hub.client_count(),
                "db": db_stats,
            });
            if auth.full
                && let Some(obj) = resp.as_object_mut()
            {
                obj.insert("socketPath".into(), json!(state.config.socket_path));
                obj.insert("home".into(), json!(state.config.home));
            }
            Ok(resp)
        }
        "system.schemas" => Ok(crate::types::export_json_schemas()),

        "workstation.launch" => {
            need_scope(auth, "task:submit")?;
            handle_workstation_launch(state, &params, auth).await
        }

        "workstation.overview" => {
            need_scope(auth, "task:read")?;
            let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(100);
            Ok(read_model::build_overview(state, limit).await)
        }

        "workstation.mission" => {
            need_scope(auth, "task:read")?;
            let tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            read_model::build_mission(state, tid).await
        }

        "workstation.resources" => {
            need_scope(auth, "local:read")?;
            Ok(read_model::build_resources(state).await)
        }

        "task.list" => {
            need_scope(auth, "task:read")?;
            let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(50);
            let status = params
                .get("status")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let cur_ts = params.get("cursorUpdatedAt").and_then(Value::as_i64);
            let cur_id = params
                .get("cursorId")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let tasks = state
                .store
                .list_tasks(status, limit, cur_ts, cur_id)
                .await?;
            let next = tasks
                .last()
                .map(|t| json!({ "cursorUpdatedAt": t.updated_at, "cursorId": t.id }));
            let open_g = state
                .store
                .list_gates(Some("open".into()), None, 200)
                .await
                .unwrap_or_default();
            let seq_max = tasks.iter().map(|t| t.last_seq).max().unwrap_or(0);
            Ok(
                json!({ "tasks": tasks, "gates": open_g, "nextCursor": next, "seq": seq_max, "version": seq_max }),
            )
        }

        "thread.list" => {
            need_scope(auth, "task:read")?;
            let tid = params.get("taskId").and_then(Value::as_str);
            let mut threads = Vec::new();
            if let Some(tid) = tid {
                if let Some(t) = state.store.get_task(tid).await? {
                    let id = t.thread_id.clone().unwrap_or_else(|| t.id.clone());
                    threads.push(json!({ "id": id, "threadId": id, "taskId": t.id, "driverKind": t.driver_kind, "status": t.status, "title": t.title }));
                }
            } else {
                let ts = state
                    .store
                    .list_tasks(
                        None,
                        params.get("limit").and_then(Value::as_i64).unwrap_or(20),
                        None,
                        None,
                    )
                    .await
                    .unwrap_or_default();
                for t in ts {
                    let id = t.thread_id.clone().unwrap_or_else(|| t.id.clone());
                    threads.push(json!({ "id": id, "threadId": id, "taskId": t.id, "driverKind": t.driver_kind, "status": t.status, "title": t.title }));
                }
            }
            Ok(json!({ "threads": threads }))
        }

        "task.get" => {
            need_scope(auth, "task:read")?;
            let tid = params
                .get("taskId")
                .or_else(|| params.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            let t = state
                .store
                .get_task(tid)
                .await?
                .ok_or_else(|| RpcError::not_found("task not found"))?;
            read_model::build_mission(state, &t.id).await
        }

        "turn.interrupt" => {
            need_scope(auth, "task:submit")?;
            let tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            state.supervisor.interrupt_turn(state, tid).await?;
            Ok(json!({ "ok": true }))
        }

        "task.cancel" => {
            need_scope(auth, "task:submit")?;
            let tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            let t = state.supervisor.cancel_task(state, tid).await?;
            Ok(json!({ "task": t, "status": t.status }))
        }

        "task.pause" => {
            need_scope(auth, "task:submit")?;
            let tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            state.supervisor.cancel_task(state, tid).await.ok();
            let t = state
                .store
                .update_task_status(tid, "paused", Some("task_paused"))
                .await?;
            Ok(json!({ "task": t }))
        }

        "task.checkpoints" => {
            need_scope(auth, "task:read")?;
            let tid = params
                .get("taskId")
                .or_else(|| params.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            let task = state
                .store
                .get_task(tid)
                .await?
                .ok_or_else(|| RpcError::not_found("task not found"))?;
            let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(50);
            let checkpoints = state.store.list_checkpoints(&task.id, limit).await?;
            let is_git = crate::gitops::is_git_repo(Path::new(&task.effective_cwd));
            Ok(json!({ "taskId": task.id, "isGitRepo": is_git, "checkpoints": checkpoints }))
        }

        "task.rewind" => {
            need_scope(auth, "task:submit")?;
            let tid = params
                .get("taskId")
                .or_else(|| params.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            let cid = params
                .get("checkpointId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("checkpointId required"))?;
            state.supervisor.rewind_task(state, tid, cid).await
        }

        "task.archive" => {
            need_scope(auth, "task:submit")?;
            let tid = params
                .get("taskId")
                .or_else(|| params.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            state.supervisor.archive_task(state, tid).await
        }

        "task.delete" => {
            need_scope(auth, "task:submit")?;
            let tid = params
                .get("taskId")
                .or_else(|| params.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            state.supervisor.delete_task(state, tid).await
        }

        "prompt.submit" => {
            need_scope(auth, "task:submit")?;
            let req: PromptSubmitRequest = serde_json::from_value(params.clone())
                .map_err(|e| RpcError::invalid(format!("invalid prompt.submit: {}", e)))?;
            state.supervisor.submit_prompt(state, &req).await
        }

        "gate.list" => {
            need_scope(auth, "gate:read")?;
            let status = params
                .get("status")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let task_id = params
                .get("taskId")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(200);
            let gates = state.store.list_gates(status, task_id, limit).await?;
            Ok(json!({ "gates": gates }))
        }

        "gate.resolve" => {
            if !has_scope(&auth.scopes, auth.full, "gate:resolve") {
                return Err(RpcError::forbidden("missing scope gate:resolve"));
            }
            let req: GateResolveRequest = serde_json::from_value(params.clone())
                .map_err(|e| RpcError::invalid(format!("invalid gate.resolve params: {}", e)))?;
            let existing = state
                .store
                .get_gate(&req.gate_id)
                .await?
                .ok_or_else(|| RpcError::not_found("gate not found"))?;
            if !auth.full
                && matches!(existing.risk_class.as_str(), "high" | "critical")
                && !has_scope(&auth.scopes, false, "gate:resolve:elevated")
            {
                return Err(RpcError::forbidden(
                    "high-risk remote gate requires step-up elevation (auth.stepUp)",
                )
                .with_reason("step_up_required"));
            }
            let (updated, transitioned) = state.store.resolve_gate_with_transition(&req).await?;
            if transitioned {
                state
                    .supervisor
                    .handle_gate_resolved_followup(state, &updated)
                    .await;
            } else {
                state.supervisor.notify_gate_resolved(updated.clone());
            }
            state.hub.publish_push(
                "overview",
                json!({ "reason": "gate_resolved", "gateId": updated.id }),
            );
            Ok(
                json!({ "gateId": updated.id, "status": updated.status, "choice": updated.choice, "revision": updated.revision, "resolution": updated }),
            )
        }

        "context.preview" => {
            need_scope(auth, "task:read")?;
            let target = params
                .get("targetDriverKind")
                .or_else(|| params.get("targetDriver"))
                .and_then(Value::as_str)
                .unwrap_or("omp-rpc");
            let task = resolve_task_for_context(state, &params).await?;
            let cap = crate::capsule::build_capsule(&state.store, &task, target).await;
            Ok(json!({
                "threadId": task.thread_id.unwrap_or_else(|| task.id.clone()), "taskId": task.id,
                "fromDriver": task.driver_kind, "targetDriverKind": target,
                "estimatedTokens": cap.estimated_tokens, "estimated_tokens": cap.estimated_tokens,
                "omittedCount": cap.omitted_count, "omitted_count": cap.omitted_count,
                "summaryMarkdown": cap.summary_markdown, "capsule": cap.capsule,
            }))
        }

        "thread.switchDriver" => {
            need_scope(auth, "local:control")?;
            let target = params
                .get("targetDriverKind")
                .or_else(|| params.get("targetDriver"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("targetDriverKind required"))?;
            let cmd = params
                .get("driverCommand")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            reject_remote_driver_overrides(auth, Some(target), cmd.as_deref())?;
            let task = resolve_task_for_context(state, &params).await?;
            state
                .supervisor
                .switch_driver(state, &task.id, target, cmd, auth.full)
                .await
        }

        "context.events" | "events.history" => {
            need_scope(auth, "task:read")?;
            let mut tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            if tid.is_none()
                && let Some(th) = params.get("threadId").and_then(Value::as_str)
            {
                if let Ok(Some(t)) = state.store.get_task_by_thread(th).await {
                    tid = Some(t.id);
                } else if let Ok(Some(t)) = state.store.get_task(th).await {
                    tid = Some(t.id);
                }
            }
            let after = params
                .get("afterSeq")
                .or_else(|| params.get("after_seq"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let before = params
                .get("beforeSeq")
                .or_else(|| params.get("before_seq"))
                .and_then(Value::as_i64)
                .filter(|&s| s > 0);
            let tail = params.get("tail").and_then(Value::as_bool).unwrap_or(false);
            let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(200);
            let (evs, has_more) = if before.is_some() || (tail && tid.is_some()) {
                state.store.recent_events_page(tid, before, limit).await
            } else {
                state.store.events_after_page(tid, after, limit).await?
            };
            let arr: Vec<Value> = evs
                .into_iter()
                .map(|e| {
                    let mut v = serde_json::to_value(&e).unwrap_or_else(|_| json!({}));
                    if let Some(m) = v.as_object_mut() {
                        m.insert("type".into(), Value::String(e.kind.clone()));
                    }
                    v
                })
                .collect();
            Ok(json!({ "events": arr, "hasMore": has_more }))
        }

        "events.subscribe" => {
            need_scope(auth, "task:read")?;
            let sub_id = new_id("sub");
            Ok(json!({ "subscriptionId": sub_id, "subscribed": true, "ack": true }))
        }

        "pool.list" => {
            need_scope(auth, "local:read")?;
            Ok(json!({ "slots": state.store.list_pool_slots().await }))
        }

        "pool.import" => {
            need_scope(auth, "local:control")?;
            let paths: Vec<String> = params
                .get("paths")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            if paths.is_empty() {
                return Err(RpcError::invalid("paths must be non-empty"));
            }
            let labels: Vec<String> = params
                .get("labels")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let reset_cmd = params
                .get("resetCmd")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let slots = state
                .store
                .import_pool_slots(paths, labels, reset_cmd)
                .await?;
            state
                .hub
                .publish_push("overview", json!({ "reason": "pool_changed" }));
            Ok(json!({ "slots": slots }))
        }

        "pool.release" => {
            need_scope(auth, "local:control")?;
            let slot_id = params
                .get("slotId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("slotId required"))?;
            let task_id = params.get("taskId").and_then(Value::as_str).unwrap_or("");
            if task_id.is_empty() {
                return Err(RpcError::invalid("taskId required to release a held slot"));
            }
            state
                .store
                .release_pool_slot(
                    slot_id,
                    task_id,
                    params
                        .get("quarantine")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                )
                .await?;
            Ok(json!({ "ok": true }))
        }

        "device.list" => {
            need_scope(auth, "local:read")?;
            Ok(
                json!({ "devices": read_model::build_resources(state).await.get("devices").cloned().unwrap_or_else(|| json!([])) }),
            )
        }

        "device.acquire" => {
            need_scope(auth, "local:control")?;
            let did = params
                .get("deviceId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("deviceId required"))?;
            let tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            let lease = state
                .store
                .acquire_device(
                    did,
                    tid,
                    params
                        .get("ttlMs")
                        .and_then(Value::as_i64)
                        .unwrap_or(30 * 60_000),
                )
                .await?;
            Ok(json!({ "lease": lease }))
        }

        "device.release" => {
            need_scope(auth, "local:control")?;
            let did = params
                .get("deviceId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("deviceId required"))?;
            let tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            state.store.release_device(did, tid).await?;
            Ok(json!({ "ok": true }))
        }

        "repo.diff" => {
            need_scope(auth, "repo:read")?;
            let cwd_str = params
                .get("cwd")
                .or_else(|| params.get("repoPath"))
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let cwd = if let Some(c) = cwd_str {
                c
            } else if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
                state
                    .store
                    .get_task(tid)
                    .await?
                    .ok_or_else(|| RpcError::not_found("task not found"))?
                    .effective_cwd
            } else {
                ".".into()
            };
            let canon_cwd =
                crate::workspace::resolve_allowed_workspace_root(state, auth, &cwd).await?;
            let (files, patch, summary) = crate::gitops::repo_diff(&canon_cwd).await?;
            Ok(json!({ "files": files, "patch": patch, "summary": summary }))
        }

        "repo.stage" => {
            need_scope(auth, "local:control")?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("path required"))?;
            let cwd = if let Some(tid) = params
                .get("taskId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                let t = state
                    .store
                    .get_task(tid)
                    .await?
                    .ok_or_else(|| RpcError::not_found("task not found"))?;
                t.effective_cwd
            } else if let Some(c) = params
                .get("cwd")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                c.to_string()
            } else {
                return Err(RpcError::invalid("taskId or cwd required"));
            };
            crate::gitops::repo_stage(Path::new(&cwd), path).await
        }

        "repo.unstage" => {
            need_scope(auth, "local:control")?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("path required"))?;
            let cwd = if let Some(tid) = params
                .get("taskId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                let t = state
                    .store
                    .get_task(tid)
                    .await?
                    .ok_or_else(|| RpcError::not_found("task not found"))?;
                t.effective_cwd
            } else if let Some(c) = params
                .get("cwd")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                c.to_string()
            } else {
                return Err(RpcError::invalid("taskId or cwd required"));
            };
            crate::gitops::repo_unstage(Path::new(&cwd), path).await
        }

        "repo.discard" => {
            need_scope(auth, "local:control")?;
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("path required"))?;
            let (cwd, protected_paths) = if let Some(tid) = params
                .get("taskId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                let t = state
                    .store
                    .get_task(tid)
                    .await?
                    .ok_or_else(|| RpcError::not_found("task not found"))?;
                (t.effective_cwd, t.protected_paths)
            } else if let Some(c) = params
                .get("cwd")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                (c.to_string(), Vec::new())
            } else {
                return Err(RpcError::invalid("taskId or cwd required"));
            };
            crate::gitops::repo_discard(Path::new(&cwd), path, &protected_paths).await
        }

        "gitlab.listMrs" => {
            need_scope(auth, "gitlab:read")?;
            let pid = params
                .get("projectId")
                .or_else(|| params.get("project"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("projectId required"))?;
            state
                .gitlab
                .list_mrs(pid, params.get("state").and_then(Value::as_str))
                .await
        }

        "gitlab.getMrDiff" => {
            need_scope(auth, "gitlab:read")?;
            let pid = params
                .get("projectId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("projectId required"))?;
            let iid = params
                .get("iid")
                .and_then(Value::as_i64)
                .ok_or_else(|| RpcError::invalid("iid required"))?;
            let (files, patch, summary) = state.gitlab.get_mr_diff(pid, iid).await?;
            Ok(json!({ "files": files, "count": files.len(), "patch": patch, "summary": summary }))
        }

        "gitlab.createDraftMr" => {
            need_scope(auth, "local:control")?;
            let pid = params
                .get("projectId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("projectId required"))?;
            let sb = params
                .get("sourceBranch")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("sourceBranch required"))?;
            let tb = params
                .get("targetBranch")
                .and_then(Value::as_str)
                .unwrap_or("main");
            let title = params
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("Workstation 交付");
            let desc = params
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            state.gitlab.create_draft_mr(pid, sb, tb, title, desc).await
        }

        "tools.exec" | "policy.analyzeCommand" => {
            need_scope(auth, "local:read")?;
            let cmd = params.get("command").and_then(Value::as_str).unwrap_or("");
            let cwd = params.get("cwd").and_then(Value::as_str).unwrap_or(".");
            let prof = params
                .get("autonomyProfile")
                .and_then(Value::as_str)
                .unwrap_or("A2");
            let dec = crate::policy::evaluate_shell(cmd, cwd, prof);
            Ok(
                json!({ "allowedWithoutGate": dec.allowed_without_gate, "riskClass": dec.risk_class, "reason": dec.reason, "actionDigest": dec.action_digest }),
            )
        }

        "verify.run" => {
            need_scope(auth, "task:submit")?;
            let tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            let t = state
                .store
                .get_task(tid)
                .await?
                .ok_or_else(|| RpcError::not_found("task not found"))?;
            check_remote_verify_commands(
                auth,
                &t.verify_commands,
                &t.effective_cwd,
                &t.autonomy_profile,
            )?;
            let policy_profile = if auth.full {
                state
                    .supervisor
                    .effective_verify_policy_profile(&t.id, &t.autonomy_profile)
            } else {
                &t.autonomy_profile
            };
            let snap =
                crate::verify::snapshot_protected(Path::new(&t.effective_cwd), &t.protected_paths);
            let res = crate::verify::execute_verification_with_policy(
                &t.verify_commands,
                Path::new(&t.effective_cwd),
                &snap,
                crate::verify::VERIFY_TIMEOUT_MS,
                None,
                policy_profile,
            )
            .await;
            Ok(
                json!({ "status": res.status, "summary": res.summary, "treeHash": res.tree_hash, "signatureHash": res.signature_hash, "protectedViolations": res.protected_violations }),
            )
        }

        "driver.list" => {
            need_scope(auth, "local:read")?;
            let omp = drivers::resolve_omp_bin(state.config.omp_bin.as_deref());
            Ok(json!({ "drivers": [
                { "kind": "omp-rpc", "label": "omp RPC (主力)", "available": omp.is_ok(), "binaryPath": omp.ok() },
                { "kind": "acp-v1", "label": "通用 ACP stdio Agent", "available": true }
            ] }))
        }

        "doctor" => {
            need_scope(auth, "local:read")?;
            let omp = drivers::resolve_omp_bin(state.config.omp_bin.as_deref());
            let git_ok = Path::new("/usr/bin/git").exists()
                || std::process::Command::new("git")
                    .arg("--version")
                    .output()
                    .map(|o| o.status.success())
                    .unwrap_or(false);
            Ok(json!({
                "ok": omp.is_ok() && git_ok, "checks": [
                    { "name": "sqlite_wal", "ok": true },
                    { "name": "git", "ok": git_ok },
                    { "name": "omp_binary", "ok": omp.is_ok(), "path": omp.unwrap_or_default() },
                    { "name": "socket", "ok": true, "path": state.config.socket_path }
                ]
            }))
        }

        "auth.createToken" | "auth.createInvite" => {
            if !auth.full {
                return Err(
                    RpcError::forbidden("token minting is only allowed on local UDS")
                        .with_reason("local_only"),
                );
            }
            let scopes: Vec<String> = params
                .get("scopes")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_else(|| vec!["task:read".into(), "gate:read".into()]);
            let pid = params
                .get("principalId")
                .and_then(Value::as_str)
                .unwrap_or("remote-user");
            let ttl = params
                .get("ttlMs")
                .and_then(Value::as_i64)
                .or(Some(7 * 24 * 3_600_000));
            let jwk = params.get("jwk").cloned();
            state
                .auth
                .create_token(pid, scopes, ttl, jwk, "access")
                .await
        }

        "auth.stepUp" => handle_auth_step_up(state, &params, auth).await,

        "repo.tree" => {
            need_scope(auth, "repo:read")?;
            let cwd = params
                .get("cwd")
                .or_else(|| params.get("repoPath"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("cwd required"))?;
            let sub = params.get("subdir").and_then(Value::as_str).unwrap_or("");
            let lim = params.get("limit").and_then(Value::as_i64).unwrap_or(300);
            let canon_cwd =
                crate::workspace::resolve_allowed_workspace_root(state, auth, cwd).await?;
            crate::gitops::repo_tree(&canon_cwd, sub, lim, &state.config.home).await
        }
        "repo.file" => {
            need_scope(auth, "repo:read")?;
            let cwd = params
                .get("cwd")
                .or_else(|| params.get("repoPath"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("cwd required"))?;
            let rel = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("path required"))?;
            let canon_cwd =
                crate::workspace::resolve_allowed_workspace_root(state, auth, cwd).await?;
            crate::gitops::repo_read_file(&canon_cwd, rel, &state.config.home).await
        }
        "mobile.devices" => {
            need_scope(auth, "evidence:read")?;
            let tools = crate::mobile::MobileToolBins::from(&state.config);
            Ok(crate::mobile::list_mobile_devices(
                &state.store,
                params.get("platform").and_then(Value::as_str),
                &tools,
            )
            .await)
        }
        "mobile.runs" => {
            need_scope(auth, "evidence:read")?;
            let tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let lim = params.get("limit").and_then(Value::as_i64).unwrap_or(20);
            Ok(json!({ "runs": state.store.list_mobile_runs(tid, lim).await }))
        }
        "mobile.artifact" => {
            need_scope(auth, "evidence:read")?;
            let pstr = params
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("path required"))?;
            let base_dir = std::fs::canonicalize(state.store.artifacts_dir())
                .map_err(|_| RpcError::not_found("artifacts dir not found"))?;
            let canon = std::fs::canonicalize(pstr)
                .map_err(|_| RpcError::not_found("screenshot artifact not found"))?;
            if !canon.starts_with(&base_dir) {
                return Err(RpcError::forbidden(
                    "artifact path must be inside workstation-server artifacts dir",
                ));
            }
            if canon.extension().and_then(|s| s.to_str()) != Some("png") {
                return Err(RpcError::invalid(
                    "only png screenshot artifacts are served",
                ));
            }
            let meta = std::fs::metadata(&canon).map_err(RpcError::internal)?;
            if meta.len() > 12 * 1024 * 1024 {
                return Err(RpcError::invalid("screenshot file exceeds 12MB"));
            }
            use base64::Engine;
            let bytes = std::fs::read(&canon).map_err(RpcError::internal)?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Ok(json!({ "path": canon.to_string_lossy(), "bytes": bytes.len(), "base64": b64 }))
        }
        "mobile.verify" => {
            need_scope(auth, "task:submit")?;
            let tid_opt = params
                .get("taskId")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let mut task_rec = None;
            if let Some(tid) = &tid_opt {
                task_rec = state.store.get_task(tid).await?.or(None);
                if task_rec.is_none() {
                    return Err(RpcError::not_found("task not found"));
                }
            }
            let inline_spec = params.get("spec").is_some();
            let m_spec: crate::mobile::MobileVerifySpec = if let Some(sv) = params.get("spec") {
                serde_json::from_value(sv.clone())
                    .map_err(|e| RpcError::invalid(format!("invalid mobile spec: {}", e)))?
            } else if let Some(tid) = &tid_opt {
                if let Some(ms) = state.store.get_task_mobile_spec(tid).await {
                    ms
                } else {
                    return Err(RpcError::invalid(
                        "no mobileSpec on task and no spec param provided",
                    ));
                }
            } else {
                return Err(RpcError::invalid("either taskId or spec is required"));
            };
            let cwd_str = params
                .get("cwd")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
                .or_else(|| task_rec.as_ref().map(|t| t.effective_cwd.clone()))
                .unwrap_or_else(|| ".".into());
            let task_profile = task_rec
                .as_ref()
                .map(|t| t.autonomy_profile.as_str())
                .unwrap_or("A2");
            if inline_spec {
                reject_remote_mobile_build_override(auth, &m_spec)?;
            } else if let Some(bc) = m_spec
                .build_command
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                check_remote_verify_commands(auth, &[bc.to_string()], &cwd_str, task_profile)?;
            }
            let policy_profile = if auth.full && crate::policy::autonomy_rank(task_profile) < 3 {
                "A3".to_string()
            } else {
                task_profile.to_string()
            };
            let run_task_id = tid_opt.unwrap_or_else(|| format!("adhoc_{}", &new_id("mvr")[..10]));
            let st_c = state.store.clone();
            let tools = crate::mobile::MobileToolBins::from(&state.config);
            let cwd_p = std::path::PathBuf::from(cwd_str);
            if params
                .get("background")
                .and_then(Value::as_bool)
                .unwrap_or(true)
            {
                let bg_tid = run_task_id.clone();
                tokio::spawn(async move {
                    let r = crate::mobile::run_mobile_verify_with_policy(
                        &st_c,
                        &bg_tid,
                        &cwd_p,
                        &m_spec,
                        &tools,
                        &policy_profile,
                    )
                    .await;
                    st_c.record_mobile_adhoc_done(&bg_tid, r.passed).await.ok();
                });
                Ok(json!({ "started": true, "taskId": run_task_id }))
            } else {
                let r = crate::mobile::run_mobile_verify_with_policy(
                    &st_c,
                    &run_task_id,
                    &cwd_p,
                    &m_spec,
                    &tools,
                    &policy_profile,
                )
                .await;
                Ok(crate::mobile::to_value(&r))
            }
        }
        "mobile.boot" => {
            need_scope(auth, "local:control")?;
            let dk = params
                .get("deviceKey")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("deviceKey required"))?;
            let tools = crate::mobile::MobileToolBins::from(&state.config);
            Ok(json!({ "ok": crate::mobile::boot_mobile_device(dk, &tools).await? }))
        }
        "mobile.shutdown" => {
            need_scope(auth, "local:control")?;
            let dk = params
                .get("deviceKey")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("deviceKey required"))?;
            let tools = crate::mobile::MobileToolBins::from(&state.config);
            Ok(json!({ "ok": crate::mobile::shutdown_mobile_device(dk, &tools).await? }))
        }
        "workflow.nodes" => {
            need_scope(auth, "task:read")?;
            let tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            let gv = state.store.get_workflow_graph_version(tid).await;
            Ok(
                json!({ "nodes": state.store.list_workflow_nodes(tid).await, "spec": state.store.get_workflow_spec(tid).await, "graphVersion": gv }),
            )
        }

        "workflow.getGraph" => {
            need_scope(auth, "task:read")?;
            let tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            let task = state
                .store
                .get_task(tid)
                .await?
                .ok_or_else(|| RpcError::not_found("task not found"))?;
            let gv = state.store.get_workflow_graph_version(tid).await;
            if task.mode != "workflow" {
                let resp = workstation_protocol::GetGraphResp {
                    task_id: tid.to_string(),
                    mode: task.mode,
                    supported: false,
                    graph_version: gv,
                    max_parallel: 0,
                    name: String::new(),
                    verify_commands: vec![],
                    cwd: String::new(),
                    has_parent_mobile: false,
                    spec: None,
                    layout: json!({}),
                    source_template_id: None,
                    source_template_version: None,
                    layers: vec![],
                    nodes: vec![],
                };
                return serde_json::to_value(resp)
                    .map_err(|e| RpcError::internal(format!("getGraph 序列化失败: {}", e)));
            }
            let spec_val = state.store.get_workflow_spec(tid).await.unwrap_or_else(|| {
                serde_json::to_value(crate::workflow::builtin_workflow_with_verify(
                    &task.objective,
                    None,
                    &task.verify_commands,
                ))
                .unwrap_or(Value::Null)
            });
            let mut spec: crate::workflow::WorkflowSpec = serde_json::from_value(spec_val)
                .map_err(|e| RpcError::internal(format!("workflowSpec parse failed: {}", e)))?;
            spec.graph_version = gv;
            let runtime_rows = state.store.list_workflow_nodes(tid).await;
            let child_map = state.store.child_runtime_map(tid).await;
            let dto_nodes =
                crate::workflow::merge_workflow_nodes_dtos(&spec, &runtime_rows, &child_map);
            let (raw_layout, src_tpl_id, src_tpl_ver) =
                state.store.get_workflow_layout_and_origin(tid).await;
            let has_layout_nodes = raw_layout
                .get("nodes")
                .and_then(Value::as_object)
                .map(|m| !m.is_empty())
                .unwrap_or(false);
            let layout = if has_layout_nodes {
                crate::workflow_templates::complete_layout(Some(&raw_layout), &spec)
            } else {
                crate::workflow_templates::complete_layout(None, &spec)
            };
            let layers = crate::workflow::topo_layers(&spec);
            let max_parallel = spec.max_parallel.unwrap_or(3);
            let name = spec.name.clone().unwrap_or_default();
            let has_mobile = state.store.get_task_mobile_spec(tid).await.is_some();
            let resp = workstation_protocol::GetGraphResp {
                task_id: tid.to_string(),
                mode: task.mode,
                supported: true,
                graph_version: gv,
                max_parallel,
                name,
                verify_commands: task.verify_commands,
                cwd: task.effective_cwd,
                has_parent_mobile: has_mobile,
                spec: Some(spec),
                layout,
                source_template_id: src_tpl_id,
                source_template_version: src_tpl_ver,
                layers,
                nodes: dto_nodes,
            };
            serde_json::to_value(resp)
                .map_err(|e| RpcError::internal(format!("getGraph 序列化失败: {}", e)))
        }

        "workflow.mutate" => {
            need_scope(auth, "task:submit")?;
            let req: workstation_protocol::WorkflowMutateRequest =
                serde_json::from_value(params.clone()).map_err(|e| {
                    RpcError::invalid(format!("workflow.mutate ops 参数格式错误: {}", e))
                })?;
            reject_remote_workflow_mutate_overrides(auth, &req)?;
            state.supervisor.mutate_workflow_request(state, req).await
        }

        "workflow.listTemplates" => {
            need_scope(auth, "task:read")?;
            let q: workstation_protocol::TemplateListQuery = serde_json::from_value(params.clone())
                .map_err(|e| RpcError::invalid(format!("listTemplates 参数格式错误: {}", e)))?;
            state
                .store
                .list_templates(q.category, q.query, q.include_archived, q.limit, q.offset)
                .await
        }

        "workflow.getTemplate" => {
            need_scope(auth, "task:read")?;
            let id = params
                .get("id")
                .or_else(|| params.get("templateId"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("模板 id required"))?;
            let detail = state
                .store
                .get_template(id)
                .await?
                .ok_or_else(|| RpcError::not_found(format!("模板不存在: {}", id)))?;
            Ok(detail)
        }

        "workflow.createTemplate" => {
            need_scope(auth, "task:submit")?;
            let input: workstation_protocol::TemplateInput = serde_json::from_value(params.clone())
                .map_err(|e| RpcError::invalid(format!("createTemplate 参数格式错误: {}", e)))?;
            if let Some(sp) = input.spec.as_ref() {
                reject_remote_workflow_spec_overrides(auth, sp)?;
            }
            crate::app_runtime::template_app_service(state)
                .create_template(input)
                .await
                .map_err(RpcError::from)
        }

        "workflow.saveDraft" => {
            need_scope(auth, "task:submit")?;
            let input: workstation_protocol::TemplateInput = serde_json::from_value(params.clone())
                .map_err(|e| RpcError::invalid(format!("saveDraft 参数格式错误: {}", e)))?;
            if let Some(sp) = input.spec.as_ref() {
                reject_remote_workflow_spec_overrides(auth, sp)?;
            }
            let actor = workstation_application::ActorContext::from_actor_id(
                params
                    .get("actor")
                    .and_then(Value::as_str)
                    .unwrap_or("local-user"),
            );
            crate::app_runtime::template_app_service(state)
                .save_draft(input, &actor)
                .await
                .map_err(RpcError::from)
        }

        "workflow.publishTemplate" => {
            need_scope(auth, "task:submit")?;
            let input: workstation_protocol::TemplateInput = serde_json::from_value(params.clone())
                .map_err(|e| RpcError::invalid(format!("publishTemplate 参数格式错误: {}", e)))?;
            if let Some(sp) = input.spec.as_ref() {
                reject_remote_workflow_spec_overrides(auth, sp)?;
            }
            let actor = workstation_application::ActorContext::from_actor_id(
                params
                    .get("actor")
                    .and_then(Value::as_str)
                    .unwrap_or("local-user"),
            );
            crate::app_runtime::template_app_service(state)
                .publish_template(input, &actor)
                .await
                .map_err(RpcError::from)
        }

        "workflow.listTemplateVersions" => {
            need_scope(auth, "task:read")?;
            let tid = params
                .get("templateId")
                .or_else(|| params.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("templateId required"))?;
            let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(30);
            let offset = params.get("offset").and_then(Value::as_i64).unwrap_or(0);
            state.store.list_template_versions(tid, limit, offset).await
        }

        "workflow.getTemplateVersion" => {
            need_scope(auth, "task:read")?;
            let tid = params
                .get("templateId")
                .or_else(|| params.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("templateId required"))?;
            let version = params
                .get("version")
                .and_then(Value::as_i64)
                .ok_or_else(|| RpcError::invalid("version required"))?;
            let v = state
                .store
                .get_template_version(tid, version)
                .await?
                .ok_or_else(|| RpcError::not_found(format!("模板版本 v{} 不存在", version)))?;
            Ok(v)
        }

        "workflow.rollbackTemplate" => {
            need_scope(auth, "task:submit")?;
            let tid = params
                .get("templateId")
                .or_else(|| params.get("id"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("templateId required"))?;
            let note = params
                .get("note")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let input = workstation_protocol::TemplateInput {
                id: Some(tid.to_string()),
                version: params.get("version").and_then(Value::as_i64),
                note,
                expected_head_version: params.get("expectedHeadVersion").and_then(Value::as_i64),
                ..Default::default()
            };
            crate::app_runtime::template_app_service(state)
                .rollback_template(input)
                .await
                .map_err(RpcError::from)
        }

        "workflow.duplicateTemplate" => {
            need_scope(auth, "task:submit")?;
            let id = params
                .get("id")
                .or_else(|| params.get("templateId"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("id required"))?;
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let version = params.get("version").and_then(Value::as_i64);
            state.store.duplicate_template(id, name, version).await
        }

        "workflow.archiveTemplate" => {
            need_scope(auth, "task:submit")?;
            let id = params
                .get("id")
                .or_else(|| params.get("templateId"))
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("id required"))?;
            let archived = params
                .get("archived")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            state.store.archive_template(id, archived).await
        }

        "workflow.validate" => {
            need_scope(auth, "task:read")?;
            let req: workstation_protocol::WorkflowValidateRequest =
                serde_json::from_value(params.clone())
                    .map_err(|e| RpcError::invalid(format!("spec 格式错误: {}", e)))?;
            let mode = req.mode.unwrap_or_else(|| "instance".to_string());
            let verify_commands = req.verify_commands.unwrap_or_default();
            let cwd = req.cwd;
            let detected = cwd
                .as_deref()
                .map(|c| crate::verify::detect_verify_commands(Path::new(c)))
                .unwrap_or_default();
            let has_parent_mobile = req.has_parent_mobile.unwrap_or(false);
            let v = crate::workflow_validate::validate_workflow_spec(
                &req.spec,
                &crate::workflow_validate::ValidateContext {
                    mode,
                    base_cwd: cwd,
                    verify_commands,
                    detected_commands: detected.clone(),
                    has_parent_mobile,
                },
            );
            let mut vv = serde_json::to_value(v).unwrap_or(Value::Null);
            if let Some(obj) = vv.as_object_mut() {
                obj.insert("detectedCommands".into(), json!(detected));
            }
            Ok(vv)
        }

        "workflow.diff" => {
            need_scope(auth, "task:read")?;
            let req: workstation_protocol::WorkflowDiffRequest =
                serde_json::from_value(params.clone())
                    .map_err(|e| RpcError::invalid(format!("diff 参数格式错误: {}", e)))?;
            let q = workstation_application::DiffGraphQuery {
                task_id: req.task_id,
                base_spec: req.base_spec,
                target_spec: req.target_spec,
                base_graph_version: req.base_graph_version,
                target_graph_version: req.target_graph_version,
            };
            crate::app_runtime::graph_app_service(state)
                .diff(q)
                .await
                .map_err(RpcError::from)
        }

        "workflow.saveLayout" => {
            need_scope(auth, "task:submit")?;
            let req: workstation_protocol::SaveLayoutRequest =
                serde_json::from_value(params.clone())
                    .map_err(|e| RpcError::invalid(format!("layout 参数格式错误: {}", e)))?;
            let task = state
                .store
                .get_task(&req.task_id)
                .await?
                .ok_or_else(|| RpcError::not_found("task not found"))?;
            if task.mode != "workflow" {
                return Err(RpcError::invalid(
                    "只有 mode=workflow 的任务支持保存 DAG 布局",
                ));
            }
            let saved_at = state
                .store
                .save_workflow_layout(&req.task_id, &req.layout)
                .await?;
            let graph_version = state.store.get_workflow_graph_version(&req.task_id).await;
            serde_json::to_value(workstation_protocol::SaveLayoutResponse {
                ok: true,
                saved_at,
                graph_version,
            })
            .map_err(|e| RpcError::internal(e.to_string()))
        }

        "workflow.history" => {
            need_scope(auth, "task:read")?;
            let tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(30);
            state.store.list_workflow_graph_history(tid, limit).await
        }

        "workflow.getVersion" => {
            need_scope(auth, "task:read")?;
            let tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            let gv = params
                .get("graphVersion")
                .or_else(|| params.get("version"))
                .and_then(Value::as_i64)
                .ok_or_else(|| RpcError::invalid("graphVersion required"))?;
            let mut entry = state
                .store
                .get_workflow_graph_version_entry(tid, gv)
                .await?
                .ok_or_else(|| {
                    RpcError::not_found(format!("图版本 v{} 快照不存在或已超出保留窗口", gv))
                })?;
            let diff_cur = if let Some(cur_sv) = state.store.get_workflow_spec(tid).await {
                match (
                    serde_json::from_value::<crate::workflow::WorkflowSpec>(
                        entry.get("spec").cloned().unwrap_or(Value::Null),
                    ),
                    serde_json::from_value::<crate::workflow::WorkflowSpec>(cur_sv),
                ) {
                    (Ok(hs), Ok(cs)) => crate::workflow_edit::diff_workflow_specs(&hs, &cs),
                    _ => Value::Null,
                }
            } else {
                Value::Null
            };
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("diffWithCurrent".into(), diff_cur);
            }
            Ok(entry)
        }

        "workflow.applySpec" => {
            need_scope(auth, "task:submit")?;
            let cmd: workstation_protocol::ApplyGraphRequest =
                serde_json::from_value(params.clone())
                    .map_err(|e| RpcError::invalid(format!("applySpec 参数格式错误: {}", e)))?;
            reject_remote_workflow_spec_overrides(auth, &cmd.spec)?;
            state.supervisor.apply_workflow_request(state, cmd).await
        }

        "workflow.rollback" => {
            need_scope(auth, "task:submit")?;
            let tid = params
                .get("taskId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("taskId required"))?;
            let target_gv = params
                .get("targetGraphVersion")
                .or_else(|| params.get("version"))
                .and_then(Value::as_i64)
                .ok_or_else(|| RpcError::invalid("targetGraphVersion required"))?;
            let entry = state
                .store
                .get_workflow_graph_version_entry(tid, target_gv)
                .await?
                .ok_or_else(|| RpcError::not_found(format!("图版本 v{} 快照不存在", target_gv)))?;
            let spec: crate::workflow::WorkflowSpec =
                serde_json::from_value(entry.get("spec").cloned().unwrap_or(Value::Null))
                    .map_err(|e| RpcError::internal(format!("历史快照 spec 解析失败: {}", e)))?;
            let exp_gv = params.get("expectedGraphVersion").and_then(Value::as_i64);
            let start = params.get("start").and_then(Value::as_bool).unwrap_or(true);
            let reset_done_ids: Vec<String> = params
                .get("resetDoneNodeIds")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(|s| s.to_string())
                        .collect()
                })
                .unwrap_or_default();
            let (cur_layout, _, _) = state.store.get_workflow_layout_and_origin(tid).await;
            let layout = crate::workflow_templates::complete_layout(Some(&cur_layout), &spec);
            let opts = crate::workflow_edit::ApplySpecOptions {
                reset_done_ids,
                reset_changed_done: false,
                force_locked: params
                    .get("forceLocked")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                cancel_node_ids: Vec::new(),
                detach_removed: false,
            };
            state
                .supervisor
                .apply_workflow_spec(
                    state,
                    tid,
                    exp_gv,
                    None,
                    "rollback",
                    &format!("回滚到图 v{}（生成新版本）", target_gv),
                    spec,
                    Some(layout),
                    opts,
                    start,
                )
                .await
        }
        "settings.get" => {
            need_scope(auth, "settings:read")?;
            let key = params.get("key").and_then(Value::as_str).unwrap_or("");
            if !is_readable_setting_key(key) {
                return Err(RpcError::forbidden("setting key not in allowlist"));
            }
            Ok(json!({ "key": key, "value": state.store.meta_get(key).await }))
        }
        "settings.set" => {
            need_scope(auth, "local:control")?;
            let key = params.get("key").and_then(Value::as_str).unwrap_or("");
            if !is_writable_setting_key(key) {
                return Err(RpcError::forbidden("setting key not in allowlist"));
            }
            let val = params.get("value").and_then(Value::as_str).unwrap_or("");
            state.store.meta_set(key, val).await?;
            Ok(json!({ "ok": true }))
        }
        "gitlab.getConfig" => {
            need_scope(auth, "gitlab:read")?;
            Ok(state.gitlab.public_config().await)
        }
        "gitlab.setConfig" => {
            need_scope(auth, "local:control")?;
            if !auth.full {
                return Err(RpcError::forbidden(
                    "GitLab credentials can only be configured from local UDS",
                )
                .with_reason("local_only"));
            }
            if let Some(u) = params
                .get("baseUrl")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                state.gitlab.set_base_url(u).await?;
            }
            if let Some(t) = params.get("token").and_then(Value::as_str) {
                state.gitlab.save_token(t).await?;
            }
            Ok(state.gitlab.public_config().await)
        }
        "gitlab.testConnection" => {
            need_scope(auth, "gitlab:read")?;
            state.gitlab.test_connection().await
        }
        "gitlab.listProjects" => {
            need_scope(auth, "gitlab:read")?;
            state
                .gitlab
                .list_projects(params.get("search").and_then(Value::as_str))
                .await
        }
        "gitlab.getMr" => {
            need_scope(auth, "gitlab:read")?;
            let pid = params
                .get("projectId")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::invalid("projectId required"))?;
            let iid = params
                .get("iid")
                .and_then(Value::as_i64)
                .ok_or_else(|| RpcError::invalid("iid required"))?;
            state.gitlab.get_mr(pid, iid).await
        }

        "mr.list" => {
            need_scope(auth, "gitlab:read")?;
            if let Some(pid) = params.get("projectId").and_then(Value::as_str) {
                return state
                    .gitlab
                    .list_mrs(pid, params.get("state").and_then(Value::as_str))
                    .await;
            }
            Ok(json!({ "mrs": [], "note": "pass projectId to query GitLab via gitlab.listMrs" }))
        }

        _ => Err(
            RpcError::new("METHOD_NOT_FOUND", format!("unknown method '{}'", method))
                .with_reason("method_not_found"),
        ),
    }
}

async fn resolve_task_for_context(state: &Arc<AppState>, params: &Value) -> RpcResult<TaskRecord> {
    if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
        return state
            .store
            .get_task(tid)
            .await?
            .ok_or_else(|| RpcError::not_found("task not found"));
    }
    if let Some(th) = params.get("threadId").and_then(Value::as_str) {
        if let Some(t) = state.store.get_task_by_thread(th).await? {
            return Ok(t);
        }
        if let Some(t) = state.store.get_task(th).await? {
            return Ok(t);
        }
    }
    Err(RpcError::not_found(
        "task/thread not found for context operation",
    ))
}

async fn replay_events_catchup(
    state: &Arc<AppState>,
    task_filter: &Option<String>,
    ev_state: &Arc<StdMutex<EventSubState>>,
    channel: &str,
    out_tx: &mpsc::Sender<Value>,
) -> RpcResult<()> {
    loop {
        let from_seq = ev_state.lock().last_seq;
        let batch = state
            .store
            .events_after(task_filter.clone(), from_seq, 500)
            .await?;
        let batch_len = batch.len();
        for ev in batch {
            let should_send = {
                let mut guard = ev_state.lock();
                if ev.seq > guard.last_seq {
                    guard.last_seq = ev.seq;
                    true
                } else {
                    false
                }
            };
            if should_send {
                let frame = json!({ "seq": ev.seq, "taskSeq": ev.task_seq, "taskId": ev.task_id, "type": ev.kind, "ts": ev.ts, "payload": ev.payload });
                out_tx
                    .send(crate::ndjson::notification(channel, frame))
                    .await
                    .map_err(|_| RpcError::internal("client channel closed during replay"))?;
            }
        }
        if batch_len < 500 {
            break;
        }
    }
    Ok(())
}

async fn drain_pending_and_activate_live(
    ev_state: &Arc<StdMutex<EventSubState>>,
    channel: &str,
    out_tx: &mpsc::Sender<Value>,
) -> RpcResult<()> {
    loop {
        let mut drained = {
            let mut guard = ev_state.lock();
            match guard.pending.as_mut() {
                Some(buf) if !buf.is_empty() => std::mem::take(buf),
                Some(_) => {
                    guard.pending = None;
                    return Ok(());
                }
                None => return Ok(()),
            }
        };
        drained.sort_by_key(|(seq, _)| *seq);
        for (seq, data) in drained {
            let should_send = {
                let mut guard = ev_state.lock();
                if seq > guard.last_seq {
                    guard.last_seq = seq;
                    true
                } else {
                    false
                }
            };
            if should_send {
                out_tx
                    .send(crate::ndjson::notification(channel, data))
                    .await
                    .map_err(|_| RpcError::internal("client channel closed during live handoff"))?;
            }
        }
    }
}

async fn handle_bridge_local(
    state: &Arc<AppState>,
    subs: &Arc<StdMutex<HashMap<String, SubSpec>>>,
    out_tx: &mpsc::Sender<Value>,
    method: &str,
    params: Value,
    auth: &ConnAuth,
) -> RpcResult<Value> {
    match method {
        "bridge.ping" | "bridge.status" => {
            Ok(json!({ "ok": true, "connected": true, "subscriptions": subs.lock().len() }))
        }
        "bridge.subscribe" => {
            let channel = params
                .get("channel")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
                .unwrap_or_else(|| new_id("sub"));
            let core_method = params
                .get("method")
                .or_else(|| params.get("subscribeMethod"))
                .and_then(Value::as_str)
                .unwrap_or("events.subscribe");
            if core_method.starts_with("bridge.") {
                return Err(RpcError::invalid("cannot subscribe to bridge-local method"));
            }
            if core_method.ends_with(".subscribe") && core_method != "events.subscribe" {
                return Err(RpcError::forbidden(
                    "bridge.subscribe cannot wrap another .subscribe method",
                ));
            }
            let base_params = params
                .get("params")
                .or_else(|| params.get("subscribeParams"))
                .cloned()
                .unwrap_or_else(|| json!({}));
            let sub_key = params
                .get("subscriptionId")
                .and_then(Value::as_str)
                .map(|s| s.to_string())
                .unwrap_or_else(|| channel.clone());
            let after_seq = params
                .get("afterSeq")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| {
                    base_params
                        .get("afterSeq")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                });

            // Authorize core_method before running snapshotMethod or registering any subscription (fail-closed).
            let topic_f = if core_method == "events.subscribe" {
                need_scope(auth, "task:read")?;
                None
            } else {
                need_scope(auth, "local:read")?;
                let topic = base_params
                    .get("topic")
                    .and_then(Value::as_str)
                    .unwrap_or(&channel)
                    .to_string();
                if !auth.full {
                    if topic == "*" {
                        return Err(RpcError::forbidden(
                            "wildcard topic subscription is not allowed on remote bridge.subscribe",
                        )
                        .with_reason("local_only"));
                    }
                    return Err(RpcError::forbidden(
                        "custom topic bridge.subscribe is only allowed on local UDS",
                    )
                    .with_reason("local_only"));
                }
                Some(topic)
            };

            let snap_method = params
                .get("snapshotMethod")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let snap_params = params
                .get("snapshotParams")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if let Some(sm) = snap_method {
                if sm.starts_with("bridge.") {
                    return Err(RpcError::invalid(
                        "snapshotMethod cannot be a bridge-local method",
                    ));
                }
                // Invoke with the caller's real identity/scopes; failures are fail-closed (never leak cross-scope snapshots).
                let snap = invoke_method(state, &sm, snap_params, auth).await?;
                let wrapped =
                    json!({ "kind": "snapshot", "afterSeq": after_seq, "snapshot": snap });
                let _ = out_tx
                    .send(crate::ndjson::notification(&channel, wrapped))
                    .await;
            }

            let ev_state = EventSubState::new_buffering(after_seq);
            if core_method == "events.subscribe" {
                let task_filter = base_params
                    .get("taskId")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string());
                // 1) Catch up bulk historical backlog before registering in `subs`.
                replay_events_catchup(state, &task_filter, &ev_state, &channel, out_tx).await?;
                // 2) Register subscription in buffering mode so the live forwarder captures newly
                //    broadcast events without advancing `last_seq` past un-replayed DB rows.
                subs.lock().insert(
                    sub_key.clone(),
                    SubSpec {
                        channel: channel.clone(),
                        kind: "events".into(),
                        topic: "events".into(),
                        task_id: task_filter.clone(),
                        ev_state: ev_state.clone(),
                    },
                );
                // 3) Replay any events committed between steps 1 and 2, then drain buffered live events and switch to live mode.
                let handoff_res = async {
                    replay_events_catchup(state, &task_filter, &ev_state, &channel, out_tx).await?;
                    drain_pending_and_activate_live(&ev_state, &channel, out_tx).await
                }
                .await;
                if let Err(e) = handoff_res {
                    subs.lock().remove(&sub_key);
                    return Err(e);
                }
            } else {
                let topic_f = topic_f.unwrap_or_else(|| channel.clone());
                let ack = invoke_method(state, core_method, base_params, auth).await?;
                subs.lock().insert(
                    sub_key.clone(),
                    SubSpec {
                        channel: channel.clone(),
                        kind: "topic".into(),
                        topic: topic_f,
                        task_id: None,
                        ev_state: EventSubState::new_inactive(),
                    },
                );
                return Ok(
                    json!({ "ok": true, "subscriptionId": sub_key, "channel": channel, "handle": ack }),
                );
            }
            Ok(
                json!({ "ok": true, "subscriptionId": sub_key, "channel": channel, "subscribed": true }),
            )
        }
        "bridge.unsubscribe" | "subscription.unsubscribe" | "rpc.unsubscribe" | "unsubscribe" => {
            let target = params
                .get("subscriptionId")
                .or_else(|| params.get("channel"))
                .or_else(|| params.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let mut map = subs.lock();
            let key_opt = if map.contains_key(target) {
                Some(target.to_string())
            } else {
                map.iter()
                    .find(|(_, s)| s.channel == target)
                    .map(|(k, _)| k.clone())
            };
            if let Some(k) = key_opt {
                map.remove(&k);
                Ok(json!({ "ok": true, "unsubscribed": true, "subscriptionId": target }))
            } else {
                Ok(json!({ "ok": true, "unsubscribed": false }))
            }
        }
        "bridge.resync" => Ok(json!({ "ok": true, "resynced": 0 })),
        _ => Err(RpcError::new(
            "METHOD_NOT_FOUND",
            format!("unknown bridge method {}", method),
        )),
    }
}

async fn handle_generic_subscribe(
    state: &Arc<AppState>,
    subs: &Arc<StdMutex<HashMap<String, SubSpec>>>,
    _req_id: &Value,
    method: &str,
    mut params: Value,
    out_tx: &mpsc::Sender<Value>,
    auth: &ConnAuth,
) -> RpcResult<Value> {
    need_scope(auth, "task:read")?;
    if method == "live.subscribe" || method == "overview.subscribe" {
        let channel = params
            .get("channel")
            .and_then(Value::as_str)
            .unwrap_or("overview")
            .to_string();
        let topic = if method == "overview.subscribe" {
            "overview".to_string()
        } else {
            params
                .get("topic")
                .and_then(Value::as_str)
                .unwrap_or("overview")
                .to_string()
        };
        let sub_id = new_id("sub");
        subs.lock().insert(
            sub_id.clone(),
            SubSpec {
                channel: channel.clone(),
                kind: "topic".into(),
                topic: topic.clone(),
                task_id: None,
                ev_state: EventSubState::new_inactive(),
            },
        );
        // Immediate initial snapshot push
        if topic == "overview" {
            let snap = read_model::build_overview(state, 100).await;
            let _ = out_tx
                .send(crate::ndjson::notification(&channel, snap))
                .await;
        }
        return Ok(json!({ "subscriptionId": sub_id, "subscribed": true, "channel": channel }));
    }
    if params.get("channel").is_none() {
        params
            .as_object_mut()
            .map(|m| m.insert("channel".into(), Value::String("events".into())));
    }
    let sub_id = params
        .get("subscriptionId")
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .unwrap_or_else(|| new_id("sub"));
    let channel = params
        .get("channel")
        .and_then(Value::as_str)
        .unwrap_or("events")
        .to_string();
    let task_id = params
        .get("taskId")
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let after = params.get("afterSeq").and_then(Value::as_i64).unwrap_or(0);
    let ev_state = EventSubState::new_buffering(after);
    replay_events_catchup(state, &task_id, &ev_state, &channel, out_tx).await?;
    subs.lock().insert(
        sub_id.clone(),
        SubSpec {
            channel: channel.clone(),
            kind: "events".into(),
            topic: "events".into(),
            task_id: task_id.clone(),
            ev_state: ev_state.clone(),
        },
    );
    let handoff_res = async {
        replay_events_catchup(state, &task_id, &ev_state, &channel, out_tx).await?;
        drain_pending_and_activate_live(&ev_state, &channel, out_tx).await
    }
    .await;
    if let Err(e) = handoff_res {
        subs.lock().remove(&sub_id);
        return Err(e);
    }
    Ok(json!({ "subscriptionId": sub_id, "subscribed": true }))
}

fn is_readable_setting_key(k: &str) -> bool {
    matches!(
        k,
        "gitlab.baseUrl" | "gitlab.projectId" | "ui.defaultTab" | "workflow.maxParallel"
    )
}

fn is_writable_setting_key(k: &str) -> bool {
    matches!(
        k,
        "gitlab.projectId" | "ui.defaultTab" | "workflow.maxParallel"
    )
}

fn reject_remote_driver_overrides(
    auth: &ConnAuth,
    driver_kind: Option<&str>,
    driver_command: Option<&str>,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    if driver_command
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
    {
        return Err(RpcError::forbidden(
            "custom driverCommand is not allowed on remote sessions (requires local UDS auth.full)",
        )
        .with_reason("local_only"));
    }
    if let Some(dk) = driver_kind.map(str::trim).filter(|s| !s.is_empty())
        && !drivers::is_allowlisted_driver_kind(dk)
    {
        return Err(RpcError::forbidden(format!(
            "custom driverKind '{}' is not allowed on remote sessions (requires local UDS auth.full)",
            dk
        ))
        .with_reason("local_only"));
    }
    Ok(())
}

fn reject_remote_mobile_build_override(
    auth: &ConnAuth,
    spec: &crate::mobile::MobileVerifySpec,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    if spec
        .build_command
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
    {
        return Err(RpcError::forbidden(
            "custom mobile.buildCommand is not allowed on remote sessions (requires local UDS auth.full)",
        )
        .with_reason("local_only"));
    }
    Ok(())
}

fn reject_remote_workflow_node_overrides(
    auth: &ConnAuth,
    node: &workstation_domain::WorkflowNodeSpec,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    if let Some(dk) = node
        .driver_kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !drivers::is_allowlisted_driver_kind(dk)
    {
        return Err(RpcError::forbidden(format!(
            "custom workflow node driverKind '{}' is not allowed on remote sessions (requires local UDS auth.full)",
            dk
        ))
        .with_reason("local_only"));
    }
    if node
        .command
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
    {
        return Err(RpcError::forbidden(
            "custom workflow command node overrides are not allowed on remote sessions (requires local UDS auth.full)",
        )
        .with_reason("local_only"));
    }
    if !node.verify_commands.is_empty() {
        return Err(RpcError::forbidden(
            "custom workflow node verifyCommands are not allowed on remote sessions (requires local UDS auth.full)",
        )
        .with_reason("local_only"));
    }
    if let Some(ms) = node.mobile.as_ref() {
        reject_remote_mobile_build_override(auth, ms)?;
    }
    Ok(())
}

fn reject_remote_workflow_spec_overrides(
    auth: &ConnAuth,
    spec: &crate::workflow::WorkflowSpec,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    for node in &spec.nodes {
        reject_remote_workflow_node_overrides(auth, node)?;
    }
    Ok(())
}

fn reject_remote_workflow_mutate_overrides(
    auth: &ConnAuth,
    req: &workstation_protocol::WorkflowMutateRequest,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    for op in &req.ops {
        match op {
            workstation_domain::GraphOp::AddNode { node, .. } => {
                reject_remote_workflow_node_overrides(auth, node)?;
            }
            workstation_domain::GraphOp::UpdateNode { patch, .. } => {
                if patch
                    .get("command")
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
                {
                    return Err(RpcError::forbidden(
                        "custom workflow command node overrides are not allowed on remote sessions (requires local UDS auth.full)",
                    )
                    .with_reason("local_only"));
                }
                if patch
                    .get("verifyCommands")
                    .and_then(Value::as_array)
                    .map(|a| !a.is_empty())
                    .unwrap_or(false)
                {
                    return Err(RpcError::forbidden(
                        "custom workflow node verifyCommands are not allowed on remote sessions (requires local UDS auth.full)",
                    )
                    .with_reason("local_only"));
                }
                if let Some(dk) = patch
                    .get("driverKind")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && !drivers::is_allowlisted_driver_kind(dk)
                {
                    return Err(RpcError::forbidden(format!(
                        "custom workflow node driverKind '{}' is not allowed on remote sessions (requires local UDS auth.full)",
                        dk
                    ))
                    .with_reason("local_only"));
                }
                if patch
                    .get("mobile")
                    .and_then(|m| m.get("buildCommand").or_else(|| m.get("build_command")))
                    .and_then(Value::as_str)
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
                {
                    return Err(RpcError::forbidden(
                        "custom mobile.buildCommand is not allowed on remote sessions (requires local UDS auth.full)",
                    )
                    .with_reason("local_only"));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn check_remote_verify_commands(
    auth: &ConnAuth,
    commands: &[String],
    cwd: &str,
    autonomy_profile: &str,
) -> RpcResult<()> {
    if auth.full {
        return Ok(());
    }
    for cmd in commands {
        let (decision, analysis) =
            crate::policy::evaluate_shell_with_analysis(cmd, cwd, autonomy_profile);
        if !decision.allowed_without_gate || !analysis.parse_ok {
            return Err(RpcError::forbidden(format!(
                "command '{}' blocked by shell policy on remote session (risk={}): {}",
                cmd, decision.risk_class, decision.reason
            ))
            .with_reason("command_policy_denied"));
        }
    }
    Ok(())
}

async fn handle_workstation_launch(
    state: &Arc<AppState>,
    params: &Value,
    auth: &ConnAuth,
) -> RpcResult<Value> {
    let mut req: LaunchRequest = serde_json::from_value(params.clone())
        .map_err(|e| RpcError::invalid(format!("invalid launch params: {}", e)))?;
    if req.goal.trim().is_empty() {
        return Err(RpcError::invalid("goal must not be empty"));
    }
    let mode = req.mode.clone().unwrap_or_else(|| "autonomy".into());
    if !matches!(mode.as_str(), "autonomy" | "workflow" | "session") {
        return Err(RpcError::invalid(format!("unknown launch mode '{}'", mode)));
    }
    reject_remote_driver_overrides(
        auth,
        req.driver_kind.as_deref(),
        req.driver_command.as_deref(),
    )?;
    if !auth.full && !req.verify_commands.is_empty() {
        return Err(RpcError::forbidden(
            "custom verifyCommands are not allowed on remote sessions (requires local UDS auth.full)",
        )
        .with_reason("local_only"));
    }
    if let Some(ms) = &req.mobile {
        reject_remote_mobile_build_override(auth, ms)?;
    }
    if req.isolation_mode.is_none() {
        req.isolation_mode = Some("auto".into());
    }
    if req.autonomy_profile.is_none() {
        req.autonomy_profile = Some("A2".into());
    }
    if req.driver_kind.is_none() {
        req.driver_kind = Some("omp-rpc".into());
    }

    // Auto-detect verify commands if empty for autonomy mode
    if req.verify_commands.is_empty()
        && mode != "session"
        && let Some(cwd) = &req.cwd
    {
        let detected = crate::verify::detect_verify_commands(Path::new(cwd));
        if !detected.is_empty() {
            req.verify_commands = detected;
        }
    }
    // Protect script files referenced in verify commands (root verify.sh, scripts/*.py, Makefile, etc.)
    let cwd_for_prot = req.cwd.as_deref().unwrap_or(".");
    for sp in
        crate::verify::extract_script_protected_paths(&req.verify_commands, Path::new(cwd_for_prot))
    {
        let already = req.protected_paths.iter().any(|existing| {
            let mut norm = existing.as_str();
            while let Some(rest) = norm.strip_prefix("./") {
                norm = rest;
            }
            norm == sp
        });
        if !already {
            req.protected_paths.push(sp);
        }
    }

    let mut src_tpl_id: Option<String> = None;
    let mut src_tpl_ver: Option<i64> = None;
    if mode == "workflow" {
        let mut ws: crate::workflow::WorkflowSpec = if let Some(v) = &req.workflow_spec {
            src_tpl_id = req
                .template_id
                .clone()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            src_tpl_ver = req.template_version;
            serde_json::from_value(v.clone())
                .map_err(|e| RpcError::invalid(format!("workflowSpec 格式错误: {}", e)))?
        } else if let Some(tid) = req
            .template_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let (sp, ver) = state
                .store
                .resolve_workflow_template_spec(tid, req.template_version)
                .await?;
            src_tpl_id = Some(tid.to_string());
            src_tpl_ver = Some(ver);
            sp
        } else {
            crate::workflow::builtin_workflow_with_verify(
                &req.goal,
                req.mobile.clone(),
                &req.verify_commands,
            )
        };
        if req.workflow_spec.is_some() {
            reject_remote_workflow_spec_overrides(auth, &ws)?;
        }
        ws.graph_version = 1;
        if let Err(e) = crate::workflow::validate_dag(&ws) {
            return Err(RpcError::invalid(e));
        }
        req.workflow_spec = Some(serde_json::to_value(&ws).unwrap_or(Value::Null));
    }
    let (task, reused) = state.store.create_task(&req, &mode).await?;
    if reused {
        let in_flight = state.supervisor.is_turn_in_flight(&task.id).await;
        let mut started = false;
        if req.auto_start && !in_flight && !matches!(task.status.as_str(), "done" | "cancelled") {
            started = state
                .supervisor
                .spawn_loop(state.clone(), &task.id, Some(task.objective.clone()))
                .await?;
        }
        let real_gv = state.store.get_workflow_graph_version(&task.id).await;
        return Ok(json!({
            "taskId": task.id, "mode": task.mode, "status": task.status, "reused": true,
            "started": started || in_flight, "threadId": task.thread_id,
            "verifyCommands": task.verify_commands, "graphVersion": real_gv,
        }));
    }
    if let Some(ms) = &req.mobile {
        let js = serde_json::to_string(ms).unwrap_or_default();
        state.store.set_task_mobile_spec(&task.id, &js).await?;
    }
    if let Some(ws) = &req.workflow_spec {
        state
            .store
            .set_task_workflow_spec(&task.id, &ws.to_string())
            .await?;
    }
    let mut launch_preflight = Value::Null;
    if mode == "workflow" {
        if let Some(ws_val) = &req.workflow_spec
            && let Ok(wspec) =
                serde_json::from_value::<crate::workflow::WorkflowSpec>(ws_val.clone())
        {
            let init_layout = match &req.workflow_layout {
                Some(l) => crate::workflow_templates::complete_layout(Some(l), &wspec),
                None => crate::workflow_templates::complete_layout(None, &wspec),
            };
            state
                .store
                .set_task_workflow_origin_and_layout(
                    &task.id,
                    src_tpl_id.as_deref(),
                    src_tpl_ver,
                    Some(&init_layout),
                )
                .await?;
            for n in &wspec.nodes {
                state
                    .store
                    .upsert_workflow_node(
                        &task.id,
                        &n.id,
                        &n.title,
                        &n.kind,
                        "pending",
                        None,
                        "",
                        Some(0),
                    )
                    .await
                    .ok();
            }
            state
                .store
                .record_initial_workflow_graph_version(
                    &task.id,
                    &wspec,
                    "launch",
                    if src_tpl_id.is_some() {
                        "从模板/蓝图实例化初始图"
                    } else {
                        "初始工作流拓扑"
                    },
                )
                .await?;
            let detected = req
                .cwd
                .as_deref()
                .map(|c| crate::verify::detect_verify_commands(Path::new(c)))
                .unwrap_or_default();
            launch_preflight =
                serde_json::to_value(crate::workflow_validate::validate_workflow_spec(
                    &wspec,
                    &crate::workflow_validate::ValidateContext {
                        mode: "instance".into(),
                        base_cwd: req.cwd.clone(),
                        verify_commands: req.verify_commands.clone(),
                        detected_commands: detected,
                        has_parent_mobile: req.mobile.is_some()
                            || wspec.nodes.iter().any(|n| n.mobile.is_some()),
                    },
                ))
                .unwrap_or(Value::Null);
        }
        if let Some(tid) = &src_tpl_id {
            state.store.touch_template_used(tid).await;
        }
    }
    let origin = if auth.full { "local" } else { "remote" };
    state
        .store
        .meta_set(&format!("task_origin:{}", task.id), origin)
        .await
        .ok();
    if auth.full {
        state.supervisor.authorize_local_task(&task.id);
        if let Some(cmd) = &req.driver_command {
            let key = if task.driver_kind.starts_with("acp") {
                format!("__task_acp:{}", task.id)
            } else {
                format!("__task_driver:{}", task.id)
            };
            state
                .supervisor
                .driver_env_extra
                .lock()
                .unwrap()
                .insert(key, cmd.clone());
        }
    }
    if mode != "session" {
        // Seed plan work units from acceptance criteria criteria items
        if let Some(crit) = req
            .acceptance_contract
            .as_ref()
            .and_then(|c| c.get("criteria"))
            .and_then(Value::as_array)
        {
            for (i, c) in crit.iter().take(10).enumerate() {
                let title = c
                    .get("description")
                    .or_else(|| c.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("验收标准");
                state
                    .store
                    .upsert_work_unit(&task.id, &format!("wu_crit_{}", i), title, "pending")
                    .await
                    .ok();
            }
        }
    }
    let mut started = false;
    if req.auto_start {
        let launched = state
            .supervisor
            .spawn_loop(state.clone(), &task.id, Some(req.goal.clone()))
            .await?;
        started = launched || state.supervisor.is_turn_in_flight(&task.id).await;
    }
    Ok(json!({
        "taskId": task.id, "mode": mode, "status": if req.auto_start { "running" } else { task.status.as_str() },
        "reused": reused, "started": started, "threadId": task.thread_id,
        "verifyCommands": req.verify_commands,
        "graphVersion": if mode == "workflow" { 1 } else { state.store.get_workflow_graph_version(&task.id).await },
        "sourceTemplateId": src_tpl_id, "sourceTemplateVersion": src_tpl_ver,
        "preflight": launch_preflight,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};
    use tokio::io::ReadBuf;

    struct CountingStream {
        inner: Cursor<Vec<u8>>,
        reads: Arc<AtomicUsize>,
    }

    impl AsyncRead for CountingStream {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for CountingStream {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Ready(Ok(buf.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn ndjson_r_reads_512kib_frame_without_byte_by_byte_reads() {
        let pad_len = 512 * 1024 - 64;
        let payload = format!(
            "{{\"id\":1,\"method\":\"system.health\",\"params\":{{\"pad\":\"{}\"}}}}\n",
            "x".repeat(pad_len)
        );
        let reads = Arc::new(AtomicUsize::new(0));
        let stream = CountingStream {
            inner: Cursor::new(payload.into_bytes()),
            reads: reads.clone(),
        };
        let (r, _w) = tokio::io::split(stream);
        let mut ndjson_r = NdjsonR::new(r);

        let val = ndjson_r
            .recv_value()
            .await
            .unwrap()
            .expect("expected JSON-RPC frame");
        assert_eq!(val["method"], json!("system.health"));
        assert_eq!(
            val["params"]["pad"].as_str().map(|s| s.len()),
            Some(pad_len)
        );
        assert_eq!(ndjson_r.recv_value().await.unwrap(), None);

        let total_reads = reads.load(Ordering::SeqCst);
        assert!(
            total_reads <= 16,
            "expected <= 16 buffered read calls for 512 KiB frame via NdjsonR, got {total_reads}"
        );
    }
}
