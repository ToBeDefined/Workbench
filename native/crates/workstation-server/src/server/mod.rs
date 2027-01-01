mod gitops;
mod mobile;
pub mod registry;
mod security;
mod system;
mod task;
mod transport;
mod workflow;

pub use registry::{RpcCapabilityModule, RpcContext, RpcFuture, RpcRouter};
pub use transport::BoxedIo;

use crate::gitlab::GitlabClient;
use crate::hub::{Hub, has_scope};
use crate::ndjson::{response_err, response_err_rpc, response_ok};
use crate::read_model;
use crate::store::Store;
use crate::supervisor::Supervisor;
use crate::types::*;
use crate::{AppState, ServerConfig};
use futures::StreamExt;
use parking_lot::Mutex as StdMutex;
use security::{event_visibility_flags, event_visible_to_auth};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::sync::{mpsc, watch};
use transport::{EventSubState, NdjsonR, NdjsonW, SubSpec, WireRead, WireWrite, WsR, WsW};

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
    {
        let sup_weak = Arc::downgrade(&supervisor);
        store.set_status_hook(Arc::new(move |task_id, status| {
            if let Some(sup) = sup_weak.upgrade() {
                sup.publish_task_status(task_id, status);
            }
        }));
    }
    for tid in store.list_local_trusted_task_ids().await {
        supervisor.authorize_local_task(&tid);
    }
    let gitlab = GitlabClient::from_env().with_runtime(store.clone(), config.home.clone());
    let auth = crate::auth::AuthManager::load_or_init(store.clone(), &config.home);
    let (shutdown_tx, _) = watch::channel(false);

    let workspace_roots_cache = crate::workspace::WorkspaceRootsCache::new(&config);
    let state = Arc::new(AppState {
        config: config.clone(),
        store,
        hub,
        supervisor,
        gitlab,
        auth,
        workspace_roots_cache,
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
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
            let certs = load_certs(config.tls_cert.as_ref().unwrap())?;
            let key = load_key(config.tls_key.as_ref().unwrap())?;
            let sc = rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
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
    use rustls::pki_types::pem::PemObject;
    Ok(rustls::pki_types::CertificateDer::pem_file_iter(p)?.collect::<Result<Vec<_>, _>>()?)
}

fn load_key(p: &Path) -> anyhow::Result<rustls::pki_types::PrivateKeyDer<'static>> {
    use rustls::pki_types::pem::PemObject;
    rustls::pki_types::PrivateKeyDer::from_pem_file(p).map_err(|e| match e {
        rustls::pki_types::pem::Error::NoItemsFound => anyhow::anyhow!("no private key found"),
        other => anyhow::Error::new(other),
    })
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
                        let targets: Vec<(String, Arc<StdMutex<EventSubState>>, bool)> = {
                            let map = subs_c.lock();
                            map.values()
                                .filter(|s| {
                                    s.kind == "events"
                                        && s.task_id
                                            .as_ref()
                                            .map(|t| t == ev.task_id.as_ref().unwrap_or(&String::new()))
                                            .unwrap_or(true)
                                })
                                .map(|s| {
                                    (
                                        s.channel.clone(),
                                        s.ev_state.clone(),
                                        event_visible_to_auth(&ev.kind, s.include_gates, s.include_evidence),
                                    )
                                })
                                .collect()
                        };
                        if targets.is_empty() {
                            continue;
                        }
                        let data = if targets.iter().any(|(_, _, visible)| *visible) {
                            Some(json!({
                                "seq": ev.seq, "taskSeq": ev.task_seq, "taskId": ev.task_id, "runId": ev.run_id,
                                "type": ev.kind, "kind": ev.kind, "eventType": ev.kind, "ts": ev.ts, "payload": ev.payload
                            }))
                        } else {
                            None
                        };
                        let mut to_send: Vec<Value> = Vec::new();
                        for (ch, st, visible) in targets {
                            let mut guard = st.lock();
                            let last = guard.last_seq;
                            if !visible {
                                if guard.pending.is_none() && ev.seq > last {
                                    guard.last_seq = ev.seq;
                                }
                                continue;
                            }
                            if let Some(ref mut pending) = guard.pending {
                                if ev.seq > last {
                                    pending.push((ev.seq, data.clone().unwrap()));
                                }
                            } else if ev.seq > last {
                                guard.last_seq = ev.seq;
                                to_send.push(crate::ndjson::notification(&ch, data.clone().unwrap()));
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

pub(super) fn need_scope(auth: &ConnAuth, scope: &str) -> RpcResult<()> {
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
    RpcRouter::default_router()
        .dispatch(state, method, params, auth)
        .await
}

async fn replay_events_catchup(
    state: &Arc<AppState>,
    task_filter: &Option<String>,
    ev_state: &Arc<StdMutex<EventSubState>>,
    channel: &str,
    out_tx: &mpsc::Sender<Value>,
    include_gates: bool,
    include_evidence: bool,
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
            if should_send && event_visible_to_auth(&ev.kind, include_gates, include_evidence) {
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

            let (include_gates, include_evidence) = event_visibility_flags(auth);
            let ev_state = EventSubState::new_buffering(after_seq);
            if core_method == "events.subscribe" {
                let task_filter = base_params
                    .get("taskId")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string());
                // 1) Catch up bulk historical backlog before registering in `subs`.
                replay_events_catchup(
                    state,
                    &task_filter,
                    &ev_state,
                    &channel,
                    out_tx,
                    include_gates,
                    include_evidence,
                )
                .await?;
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
                        include_gates,
                        include_evidence,
                    },
                );
                // 3) Replay any events committed between steps 1 and 2, then drain buffered live events and switch to live mode.
                let handoff_res = async {
                    replay_events_catchup(
                        state,
                        &task_filter,
                        &ev_state,
                        &channel,
                        out_tx,
                        include_gates,
                        include_evidence,
                    )
                    .await?;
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
                        include_gates,
                        include_evidence,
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
    let (include_gates, include_evidence) = event_visibility_flags(auth);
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
                include_gates,
                include_evidence,
            },
        );
        // Immediate initial snapshot push
        if topic == "overview" {
            let snap = read_model::build_overview(state, 100, include_gates).await;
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
    replay_events_catchup(
        state,
        &task_id,
        &ev_state,
        &channel,
        out_tx,
        include_gates,
        include_evidence,
    )
    .await?;
    subs.lock().insert(
        sub_id.clone(),
        SubSpec {
            channel: channel.clone(),
            kind: "events".into(),
            topic: "events".into(),
            task_id: task_id.clone(),
            ev_state: ev_state.clone(),
            include_gates,
            include_evidence,
        },
    );
    let handoff_res = async {
        replay_events_catchup(
            state,
            &task_id,
            &ev_state,
            &channel,
            out_tx,
            include_gates,
            include_evidence,
        )
        .await?;
        drain_pending_and_activate_live(&ev_state, &channel, out_tx).await
    }
    .await;
    if let Err(e) = handoff_res {
        subs.lock().remove(&sub_id);
        return Err(e);
    }
    Ok(json!({ "subscriptionId": sub_id, "subscribed": true }))
}
