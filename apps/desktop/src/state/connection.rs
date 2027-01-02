use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopPaths {
    pub config_dir: std::path::PathBuf,
    pub default_socket: String,
    pub socket_override: Option<String>,
    pub detected_editors_override: Option<Vec<crate::editor::DetectedEditor>>,
}

impl DesktopPaths {
    pub fn from_env() -> Self {
        let socket_override = std::env::var("WORKSTATION_CORE_SOCKET")
            .ok()
            .filter(|v| !v.trim().is_empty());
        let detected_editors_override = std::env::var("WORKSTATION_DETECTED_EDITORS")
            .ok()
            .map(|raw| crate::editor::parse_detected_editors_override(&raw));
        Self {
            config_dir: default_dpop_dir(),
            default_socket: default_local_socket(),
            socket_override,
            detected_editors_override,
        }
    }

    pub fn new(
        config_dir: impl Into<std::path::PathBuf>,
        default_socket: impl Into<String>,
    ) -> Self {
        Self {
            config_dir: config_dir.into(),
            default_socket: default_socket.into(),
            socket_override: None,
            detected_editors_override: None,
        }
    }

    pub fn with_socket_override(mut self, socket: impl Into<String>) -> Self {
        let s = socket.into();
        if !s.trim().is_empty() {
            self.socket_override = Some(s);
        }
        self
    }

    pub fn with_detected_editors_csv(mut self, csv: &str) -> Self {
        self.detected_editors_override = Some(crate::editor::parse_detected_editors_override(csv));
        self
    }
}

impl Store {
    pub fn local_socket_path(&self) -> String {
        self.infra.transport.local_socket.lock().unwrap().clone()
    }

    pub(super) fn close_active_transports(&self) {
        let prev_transport = self.infra.transport.rpc.lock().unwrap().take();
        let prev_local = self.infra.transport.local_client.lock().unwrap().take();
        if let Some(prev) = prev_transport {
            prev.close();
        }
        if let Some(prev) = prev_local {
            prev.close();
        }
    }

    pub fn persist_connection_config(&self, mode: &str) {
        let mut cfg = DesktopConfig::load_from_dir(&self.infra.host.config_dir);
        cfg.transport_mode = if mode == "wss" {
            "wss".to_string()
        } else {
            "uds".to_string()
        };
        cfg.local_socket_path = self.local_socket_path();
        cfg.remote_url = self.settings.remote_url.get().trim().to_string();
        cfg.remote_ca_path = self.settings.remote_ca_path.get().trim().to_string();
        cfg.remote_insecure = self.settings.remote_insecure.get();
        cfg.recent_repos = self.launch.recent_repos.get();
        cfg.dev_diagnostics = self.settings.dev_diagnostics.get();
        cfg.default_models = self.settings.default_models.get();
        cfg.default_reasoning_efforts = self.settings.default_reasoning_efforts.get();
        let _ = cfg.save_to_dir(&self.infra.host.config_dir);
    }

    pub fn set_dev_diagnostics(&self, enabled: bool) {
        self.settings.dev_diagnostics.set(enabled);
        if !enabled {
            set_fps_enabled(false);
        }
        let mut cfg = DesktopConfig::load_from_dir(&self.infra.host.config_dir);
        cfg.dev_diagnostics = enabled;
        let _ = cfg.save_to_dir(&self.infra.host.config_dir);
    }

    pub fn most_recent_valid_repo(&self) -> Option<String> {
        self.launch
            .recent_repos
            .get()
            .into_iter()
            .find(|p| !p.trim().is_empty() && std::path::Path::new(p.trim()).is_dir())
    }

    pub fn record_recent_repo(&self, path: &str) {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut cfg = DesktopConfig::load_from_dir(&self.infra.host.config_dir);
        cfg.recent_repos = self.launch.recent_repos.get();
        cfg.record_recent_repo(trimmed);
        self.launch.recent_repos.set(cfg.recent_repos.clone());
        let _ = cfg.save_to_dir(&self.infra.host.config_dir);
    }

    pub fn select_recent_repo(&self, path: &str) {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return;
        }
        self.launch.launch_cwd.set(trimmed.to_string());
        self.record_recent_repo(trimmed);
    }

    pub fn recent_repo_candidates(&self) -> Vec<String> {
        let recent = self.launch.recent_repos.get();
        let ov = self.nav.overview.get();
        let mission_dirs: Vec<(&str, &str)> = ov
            .missions
            .iter()
            .map(|m| (m.effective_cwd.as_str(), m.cwd.as_str()))
            .collect();
        workstation_desktop_core::collect_recent_repo_candidates(&recent, &mission_dirs, 8)
    }

    pub fn retry_connection(&self) {
        if self.conn.conn_mode.get() == "wss" {
            self.connect_remote();
        } else {
            let sock = self.settings.local_socket_input.get();
            self.connect_local(&sock);
        }
    }

    fn make_transport_callbacks(&self, tgen: u64) -> (LifecycleCallback, PushCallback) {
        let infra_push = Arc::clone(&self.infra);
        let infra_lc = Arc::clone(&self.infra);
        let push_cb: PushCallback = Arc::new(move |channel, data| {
            if infra_push
                .transport
                .push
                .transport_gen
                .load(Ordering::SeqCst)
                == tgen
            {
                let _ = infra_push
                    .transport
                    .tagged_push_tx
                    .send((tgen, channel, data));
            }
        });
        let lifecycle_cb: LifecycleCallback = Arc::new(move |ev| {
            if infra_lc.transport.push.transport_gen.load(Ordering::SeqCst) != tgen {
                return;
            }
            let payload = match ev {
                ConnectionEvent::Connecting => json!({"kind": "connecting"}),
                ConnectionEvent::Connected { scopes } => {
                    json!({"kind": "connected", "scopes": scopes})
                }
                ConnectionEvent::Failed { error } => json!({"kind": "failed", "error": error}),
                ConnectionEvent::Disconnected { reason } => {
                    json!({"kind": "disconnected", "reason": reason})
                }
            };
            let _ = infra_lc.transport.tagged_push_tx.send((
                tgen,
                "workstation_nsh_lifecycle".to_string(),
                payload,
            ));
        });
        (lifecycle_cb, push_cb)
    }

    pub fn connect_local(&self, socket_path: &str) {
        self.connect_local_with_persist(socket_path, true);
    }

    pub(super) fn connect_local_with_persist(&self, socket_path: &str, persist: bool) {
        let path = if socket_path.trim().is_empty() {
            self.infra.host.default_socket.clone()
        } else {
            socket_path.trim().to_string()
        };
        *self.infra.transport.local_socket.lock().unwrap() = path.clone();
        self.settings.local_socket_input.set(path.clone());
        *self.infra.transport.push.last_seen_seq.lock().unwrap() = 0;
        self.infra
            .transport
            .push
            .domain_sub_epoch
            .store(0, Ordering::SeqCst);
        self.reset_push_health();
        self.infra
            .transport
            .push
            .stream_sub_keys
            .lock()
            .unwrap()
            .clear();

        let tgen = self
            .infra
            .transport
            .push
            .transport_gen
            .fetch_add(1, Ordering::SeqCst)
            + 1;
        let epoch = self
            .infra
            .transport
            .push
            .conn_epoch
            .fetch_add(1, Ordering::SeqCst)
            + 1;
        self.conn.capabilities.update(|cap| {
            workstation_desktop_core::reduce_capabilities(
                cap,
                workstation_desktop_core::CapabilityEvent::ConnectionReset { epoch },
            );
        });
        self.close_active_transports();
        self.set_connection_state(workstation_desktop_core::ConnectionState::Connecting);
        self.set_dock_badge(0);
        self.conn.last_conn_error.set(String::new());
        self.infra
            .features
            .notice
            .pending_connect
            .store(persist, Ordering::SeqCst);

        let (lifecycle_cb, push_cb) = self.make_transport_callbacks(tgen);
        let client = UdsClient::new_with_lifecycle(path.clone(), lifecycle_cb, push_cb);
        let tr: Arc<dyn RpcTransport> = client.clone();
        self.infra
            .transport
            .local_client
            .lock()
            .unwrap()
            .replace(client);
        self.infra.transport.rpc.lock().unwrap().replace(tr);
        self.conn.conn_mode.set("uds".to_string());
        self.conn.conn_endpoint.set(path);
        self.conn
            .active_scopes
            .set("本机全权 (local UDS)".to_string());
        if persist {
            self.persist_connection_config("uds");
            self.set_notice("正在连接本地 UDS 服务…", "info");
        }
        self.infra
            .features
            .dirty
            .last_ms
            .store(now_ms().saturating_sub(1000), Ordering::SeqCst);
        self.mark_dirty(true);
    }

    pub fn connect_remote(&self) {
        let raw_url = self.settings.remote_url.get().trim().to_string();
        let token = self.settings.remote_token.get().trim().to_string();
        if raw_url.is_empty() || token.is_empty() {
            let msg = "远程连接需要填写 wss:// 地址与 Token（可点下方一键签发 Token）";
            self.conn.last_conn_error.set(msg.to_string());
            self.set_notice(msg, "warn");
            return;
        }
        if let Err(e) = WsClient::validate_url(&raw_url) {
            let msg = format!("创建远程连接失败: {e}");
            self.conn.last_conn_error.set(msg.clone());
            self.set_notice(msg, "bad");
            return;
        }
        let ca_path = self.settings.remote_ca_path.get().trim().to_string();
        let ca_pem = if ca_path.is_empty() {
            None
        } else {
            match std::fs::read(&ca_path) {
                Ok(b) => Some(b),
                Err(e) => {
                    let msg = format!("读取 CA 证书失败: {e}");
                    self.conn.last_conn_error.set(msg.clone());
                    self.set_notice(msg, "bad");
                    return;
                }
            }
        };
        let tgen = self
            .infra
            .transport
            .push
            .transport_gen
            .fetch_add(1, Ordering::SeqCst)
            + 1;
        let epoch = self
            .infra
            .transport
            .push
            .conn_epoch
            .fetch_add(1, Ordering::SeqCst)
            + 1;
        self.conn.capabilities.update(|cap| {
            workstation_desktop_core::reduce_capabilities(
                cap,
                workstation_desktop_core::CapabilityEvent::ConnectionReset { epoch },
            );
        });
        self.close_active_transports();
        self.set_connection_state(workstation_desktop_core::ConnectionState::Connecting);
        self.set_dock_badge(0);
        self.conn.last_conn_error.set(String::new());
        self.conn
            .active_scopes
            .set("正在完成 DPoP 鉴权…".to_string());
        *self.infra.transport.push.last_seen_seq.lock().unwrap() = 0;
        self.infra
            .transport
            .push
            .domain_sub_epoch
            .store(0, Ordering::SeqCst);
        self.reset_push_health();
        self.infra
            .transport
            .push
            .stream_sub_keys
            .lock()
            .unwrap()
            .clear();
        self.infra
            .features
            .notice
            .pending_connect
            .store(true, Ordering::SeqCst);

        let (lifecycle_cb, push_cb) = self.make_transport_callbacks(tgen);
        match WsClient::new_with_lifecycle(
            &raw_url,
            &token,
            self.infra.session.dpop.clone(),
            ca_pem,
            self.settings.remote_insecure.get(),
            lifecycle_cb,
            push_cb,
        ) {
            Ok(ws) => {
                let tr: Arc<dyn RpcTransport> = ws;
                self.infra.transport.rpc.lock().unwrap().replace(tr);
                self.conn.conn_mode.set("wss".to_string());
                self.conn.conn_endpoint.set(raw_url);
                self.persist_connection_config("wss");
                self.set_notice("正在连接远程服务器并完成 DPoP 设备绑定鉴权…", "info");
            }
            Err(e) => {
                self.set_connection_state(workstation_desktop_core::ConnectionState::Disconnected);
                let msg = format!("创建远程连接失败: {e}");
                self.conn.last_conn_error.set(msg.clone());
                self.set_notice(msg, "bad");
            }
        }
    }
}

pub fn default_local_socket() -> String {
    if let Ok(v) = std::env::var("WORKSTATION_CORE_SOCKET")
        && !v.is_empty()
    {
        return v;
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    format!("{home}/.workstation/workstation.sock")
}
