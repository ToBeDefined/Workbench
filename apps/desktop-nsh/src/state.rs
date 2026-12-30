use crate::dpop::{DPoPKey, default_dpop_dir};
use crate::pty::PtySession;
use crate::rpc::{PushCallback, RpcError, RpcTransport, StatusCallback, UdsClient, WsClient, call_typed};
use crate::timeline::{build_mobile_steps_from_text, build_timeline, split_verify_commands};
use crate::types::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use nsh_core::prelude::*;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct PendingGate {
    pub gate_id: String,
    pub choice: String,
    pub digest: String,
    pub revision: i64,
}

pub struct StoreInfra {
    pub transport: Mutex<Option<Arc<dyn RpcTransport>>>,
    pub local_client: Mutex<Option<Arc<UdsClient>>>,
    pub local_socket: Mutex<String>,
    pub dpop: Arc<DPoPKey>,
    pub push_tx: mpsc::Sender<(String, Value)>,
    pub push_rx: Mutex<mpsc::Receiver<(String, Value)>>,
    pub dirty_overview: AtomicBool,
    pub dirty_mission: AtomicBool,
    pub last_dirty_ms: AtomicU64,
    pub toast_expire_ms: AtomicU64,
    pub pending_gate: Mutex<Option<PendingGate>>,
    pub started: AtomicBool,
    pub intervals_started: AtomicBool,
}

#[derive(Clone)]
pub struct Store {
    pub infra: Arc<StoreInfra>,

    pub connected: Signal<bool>,
    pub conn_mode: Signal<String>,
    pub conn_endpoint: Signal<String>,
    pub active_scopes: Signal<String>,
    pub notice: Signal<String>,
    pub notice_tone: Signal<String>,
    pub notice_seq: Signal<u64>,
    pub toast_visible: Signal<bool>,

    pub active_tab: Signal<String>,
    pub sidebar_open: Signal<bool>,
    pub selected_id: Signal<String>,
    pub overview: Signal<Overview>,
    pub task_search: Signal<String>,
    pub task_filter: Signal<String>,
    pub board_filter: Signal<String>,
    pub utility_open: Signal<bool>,

    pub ledger: Signal<Mission>,
    pub detail_tab: Signal<String>,
    pub timeline: Signal<Vec<TimelineItem>>,
    pub stream_text: Signal<String>,
    pub steer_text: Signal<String>,
    pub steer_mode: Signal<String>,

    pub gates: Signal<Vec<Gate>>,
    pub busy_gate: Signal<String>,

    pub diff_files: Signal<Vec<DiffFile>>,
    pub diff_patch: Signal<String>,
    pub diff_summary: Signal<String>,
    pub diff_sel: Signal<usize>,
    pub diff_all_files: Signal<bool>,
    pub diff_layout: Signal<String>,
    pub diff_loading: Signal<bool>,

    pub resources: Signal<Resources>,
    pub pool_path: Signal<String>,
    pub pool_subtab: Signal<String>,

    pub mobile_devices: Signal<Vec<MobileDevice>>,
    pub mobile_platform_filter: Signal<String>,
    pub mobile_runs: Signal<Vec<MobileRun>>,
    pub mobile_all_runs: Signal<Vec<MobileRun>>,
    pub mobile_sel_run: Signal<usize>,
    pub mobile_shot_uri: Signal<String>,
    pub shot_zoom_open: Signal<bool>,
    pub mobile_adhoc_cwd: Signal<String>,
    pub mobile_adhoc_assert: Signal<String>,
    pub mobile_adhoc_steps: Signal<String>,
    pub mobile_busy: Signal<bool>,

    pub ctx_subtab: Signal<String>,
    pub capsule_driver: Signal<String>,
    pub capsule_md: Signal<String>,
    pub capsule_meta: Signal<String>,
    pub capsule_loading: Signal<bool>,

    pub composer_open: Signal<bool>,
    pub launch_goal: Signal<String>,
    pub launch_cwd: Signal<String>,
    pub launch_verify: Signal<String>,
    pub launch_protected: Signal<String>,
    pub launch_mode: Signal<String>,
    pub launch_iso: Signal<String>,
    pub launch_auto: Signal<String>,
    pub launch_driver: Signal<String>,
    pub launch_acp_cmd: Signal<String>,
    pub launch_max_attempts: Signal<String>,
    pub launch_budget: Signal<String>,
    pub launch_mobile_on: Signal<bool>,
    pub launch_mobile_plat: Signal<String>,
    pub launch_mobile_assert: Signal<String>,
    pub launch_busy: Signal<bool>,

    pub omni_open: Signal<bool>,
    pub omni_goal: Signal<String>,
    pub omni_mode: Signal<String>,
    pub omni_warroom: Signal<bool>,

    pub mr_project_id: Signal<String>,
    pub mr_state_filter: Signal<String>,
    pub mr_search: Signal<String>,
    pub mr_list: Signal<Vec<MRItem>>,
    pub mr_projects: Signal<Vec<GitLabProject>>,
    pub mr_sel: Signal<i64>,
    pub mr_detail: Signal<MRItem>,
    pub mr_files: Signal<Vec<DiffFile>>,
    pub mr_diff_sel: Signal<usize>,
    pub mr_diff_layout: Signal<String>,
    pub mr_loading: Signal<bool>,
    pub gitlab_config: Signal<GitLabConfig>,
    pub mr_draft_open: Signal<bool>,
    pub mr_draft_source: Signal<String>,
    pub mr_draft_target: Signal<String>,
    pub mr_draft_title: Signal<String>,
    pub mr_draft_desc: Signal<String>,
    pub mr_draft_busy: Signal<bool>,
    pub mr_draft_result: Signal<String>,

    pub code_root: Signal<String>,
    pub code_root_input: Signal<String>,
    pub code_subdir: Signal<String>,
    pub code_parent: Signal<String>,
    pub code_entries: Signal<Vec<RepoEntry>>,
    pub code_sel_path: Signal<String>,
    pub code_file_content: Signal<String>,
    pub code_file_info: Signal<String>,
    pub code_err: Signal<String>,
    pub code_loading: Signal<bool>,

    pub local_socket_input: Signal<String>,
    pub remote_url: Signal<String>,
    pub remote_token: Signal<String>,
    pub remote_ca_path: Signal<String>,
    pub remote_insecure: Signal<bool>,
    pub dpop_jwk: Signal<String>,
    pub dpop_jkt: Signal<String>,
    pub mint_preset: Signal<String>,
    pub minted_token: Signal<String>,
    pub mint_status: Signal<String>,
    pub mint_busy: Signal<bool>,
    pub gl_base_url: Signal<String>,
    pub gl_token: Signal<String>,
    pub gl_status: Signal<String>,
    pub gl_busy: Signal<bool>,
    pub step_up_open: Signal<bool>,
    pub step_up_code: Signal<String>,
    pub step_up_error: Signal<String>,
    pub step_up_busy: Signal<bool>,

    pub diff_window_open: Signal<bool>,
    pub board_window_open: Signal<bool>,
    pub term_window_open: Signal<bool>,
    pub terminal_cwd: Signal<String>,
    pub terminal_session: Signal<u64>,
}

impl Store {
    pub fn new(default_socket: String) -> Self {
        Self::build(Some(default_socket), None)
    }

    pub fn with_transport(transport: Arc<dyn RpcTransport>) -> Self {
        Self::build(None, Some(transport))
    }

    fn build(socket: Option<String>, preset_transport: Option<Arc<dyn RpcTransport>>) -> Self {
        let (push_tx, push_rx) = mpsc::channel();
        let dpop = Arc::new(
            DPoPKey::load_or_create(&default_dpop_dir())
                .unwrap_or_else(|_| DPoPKey::from_seed([9u8; 32])),
        );
        let local_socket = socket.unwrap_or_else(default_local_socket);
        let dpop_jwk = dpop.public_jwk_json();
        let dpop_jkt = dpop.thumbprint();
        let infra = Arc::new(StoreInfra {
            transport: Mutex::new(preset_transport),
            local_client: Mutex::new(None),
            local_socket: Mutex::new(local_socket.clone()),
            dpop,
            push_tx,
            push_rx: Mutex::new(push_rx),
            dirty_overview: AtomicBool::new(true),
            dirty_mission: AtomicBool::new(true),
            last_dirty_ms: AtomicU64::new(now_ms()),
            toast_expire_ms: AtomicU64::new(0),
            pending_gate: Mutex::new(None),
            started: AtomicBool::new(false),
            intervals_started: AtomicBool::new(false),
        });
        Self {
            infra,
            connected: signal(false),
            conn_mode: signal("uds".to_string()),
            conn_endpoint: signal(local_socket.clone()),
            active_scopes: signal("本机全权 (local UDS)".to_string()),
            notice: signal(String::new()),
            notice_tone: signal("info".to_string()),
            notice_seq: signal(0_u64),
            toast_visible: signal(false),

            active_tab: signal("task".to_string()),
            sidebar_open: signal(true),
            selected_id: signal(String::new()),
            overview: signal(Overview::default()),
            task_search: signal(String::new()),
            task_filter: signal("all".to_string()),
            board_filter: signal("all".to_string()),
            utility_open: signal(false),

            ledger: signal(Mission::default()),
            detail_tab: signal("session".to_string()),
            timeline: signal(Vec::<TimelineItem>::new()),
            stream_text: signal(String::new()),
            steer_text: signal(String::new()),
            steer_mode: signal("auto".to_string()),

            gates: signal(Vec::<Gate>::new()),
            busy_gate: signal(String::new()),

            diff_files: signal(Vec::<DiffFile>::new()),
            diff_patch: signal(String::new()),
            diff_summary: signal(String::new()),
            diff_sel: signal(0_usize),
            diff_all_files: signal(false),
            diff_layout: signal("split".to_string()),
            diff_loading: signal(false),

            resources: signal(Resources::default()),
            pool_path: signal(String::new()),
            pool_subtab: signal("pool".to_string()),

            mobile_devices: signal(Vec::<MobileDevice>::new()),
            mobile_platform_filter: signal("ios".to_string()),
            mobile_runs: signal(Vec::<MobileRun>::new()),
            mobile_all_runs: signal(Vec::<MobileRun>::new()),
            mobile_sel_run: signal(0_usize),
            mobile_shot_uri: signal(String::new()),
            shot_zoom_open: signal(false),
            mobile_adhoc_cwd: signal(String::new()),
            mobile_adhoc_assert: signal(String::new()),
            mobile_adhoc_steps: signal(String::new()),
            mobile_busy: signal(false),

            ctx_subtab: signal("plan".to_string()),
            capsule_driver: signal("omp-rpc".to_string()),
            capsule_md: signal(String::new()),
            capsule_meta: signal(String::new()),
            capsule_loading: signal(false),

            composer_open: signal(false),
            launch_goal: signal(String::new()),
            launch_cwd: signal(String::new()),
            launch_verify: signal(String::new()),
            launch_protected: signal(String::new()),
            launch_mode: signal("autonomy".to_string()),
            launch_iso: signal("auto".to_string()),
            launch_auto: signal("A2".to_string()),
            launch_driver: signal("omp-rpc".to_string()),
            launch_acp_cmd: signal(String::new()),
            launch_max_attempts: signal("4".to_string()),
            launch_budget: signal(String::new()),
            launch_mobile_on: signal(false),
            launch_mobile_plat: signal("ios".to_string()),
            launch_mobile_assert: signal(String::new()),
            launch_busy: signal(false),

            omni_open: signal(false),
            omni_goal: signal(String::new()),
            omni_mode: signal("autonomy".to_string()),
            omni_warroom: signal(false),

            mr_project_id: signal(String::new()),
            mr_state_filter: signal("opened".to_string()),
            mr_search: signal(String::new()),
            mr_list: signal(Vec::<MRItem>::new()),
            mr_projects: signal(Vec::<GitLabProject>::new()),
            mr_sel: signal(0_i64),
            mr_detail: signal(MRItem::default()),
            mr_files: signal(Vec::<DiffFile>::new()),
            mr_diff_sel: signal(0_usize),
            mr_diff_layout: signal("split".to_string()),
            mr_loading: signal(false),
            gitlab_config: signal(GitLabConfig::default()),
            mr_draft_open: signal(false),
            mr_draft_source: signal(String::new()),
            mr_draft_target: signal("main".to_string()),
            mr_draft_title: signal(String::new()),
            mr_draft_desc: signal(String::new()),
            mr_draft_busy: signal(false),
            mr_draft_result: signal(String::new()),

            code_root: signal(String::new()),
            code_root_input: signal(String::new()),
            code_subdir: signal(String::new()),
            code_parent: signal(String::new()),
            code_entries: signal(Vec::<RepoEntry>::new()),
            code_sel_path: signal(String::new()),
            code_file_content: signal(String::new()),
            code_file_info: signal(String::new()),
            code_err: signal(String::new()),
            code_loading: signal(false),

            local_socket_input: signal(local_socket),
            remote_url: signal(String::new()),
            remote_token: signal(String::new()),
            remote_ca_path: signal(String::new()),
            remote_insecure: signal(false),
            dpop_jwk: signal(dpop_jwk),
            dpop_jkt: signal(dpop_jkt),
            mint_preset: signal("operator".to_string()),
            minted_token: signal(String::new()),
            mint_status: signal(String::new()),
            mint_busy: signal(false),
            gl_base_url: signal(String::new()),
            gl_token: signal(String::new()),
            gl_status: signal(String::new()),
            gl_busy: signal(false),
            step_up_open: signal(false),
            step_up_code: signal(String::new()),
            step_up_error: signal(String::new()),
            step_up_busy: signal(false),

            diff_window_open: signal(false),
            board_window_open: signal(false),
            term_window_open: signal(false),
            terminal_cwd: signal(String::new()),
            terminal_session: signal(0_u64),
        }
    }

    pub fn transport(&self) -> Option<Arc<dyn RpcTransport>> {
        self.infra.transport.lock().unwrap().clone()
    }

    pub fn set_notice(&self, msg: impl Into<String>, tone: &str) {
        self.notice.set(msg.into());
        self.notice_tone.set(tone.to_string());
        self.notice_seq.update(|n| *n += 1);
        let ttl = if tone == "bad" { 4600 } else { 3400 };
        self.infra.toast_expire_ms.store(now_ms() + ttl, Ordering::SeqCst);
        self.toast_visible.set(true);
    }

    pub fn dismiss_toast(&self) {
        self.infra.toast_expire_ms.store(0, Ordering::SeqCst);
        self.toast_visible.set(false);
    }

    fn mark_dirty(&self, mission: bool) {
        self.infra.dirty_overview.store(true, Ordering::SeqCst);
        if mission {
            self.infra.dirty_mission.store(true, Ordering::SeqCst);
        }
        self.infra.last_dirty_ms.store(now_ms(), Ordering::SeqCst);
    }

    pub fn start_engine_loops(&self) {
        self.start_intervals_only();
        self.connect_local(&self.local_socket_path());
    }

    pub fn start_engine_loops_with(&self, transport: Arc<dyn RpcTransport>) {
        self.start_intervals_only();
        self.infra.transport.lock().unwrap().replace(transport);
        self.connected.set(true);
        self.infra.last_dirty_ms.store(now_ms().saturating_sub(1000), Ordering::SeqCst);
        self.refresh_all();
    }

    fn start_intervals_only(&self) {
        if self.infra.intervals_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let st = self.clone();
        set_interval(Duration::from_millis(70), move || {
            st.tick_pushes();
        });
        let st2 = self.clone();
        set_interval(Duration::from_millis(150), move || {
            st2.tick_refresh_coalescer();
        });
    }

    fn tick_pushes(&self) {
        let events: Vec<(String, Value)> = {
            let rx = self.infra.push_rx.lock().unwrap();
            rx.try_iter().take(500).collect()
        };
        if events.is_empty() {
            return;
        }
        let mut dirty_m = false;
        let mut dirty_o = false;
        let sel = self.selected_id.get();
        let mut delta_buf = String::new();
        for (channel, data) in events {
            if channel == "wb_nsh_status" {
                let conn = data.get("connected").and_then(Value::as_bool).unwrap_or(false);
                self.connected.set(conn);
                continue;
            }
            if channel == "wb_nsh_open" {
                dirty_o = true;
                dirty_m = true;
                continue;
            }
            if channel == "wb_domain_events" {
                dirty_o = true;
                dirty_m = true;
            } else if channel == "wb_hub_push" {
                dirty_o = true;
                dirty_m = true;
                if let Some(topic) = data.get("_topic").and_then(Value::as_str) {
                    if let Some(tid) = topic.strip_prefix("task_stream:") {
                        if tid == sel {
                            if data.get("kind").and_then(Value::as_str) == Some("text_delta") {
                                if let Some(txt) = data.get("text").and_then(Value::as_str) {
                                    delta_buf.push_str(txt);
                                }
                            }
                        }
                    }
                }
            }
        }
        if !delta_buf.is_empty() {
            self.stream_text.update(|s| s.push_str(&delta_buf));
        }
        if dirty_o {
            self.infra.dirty_overview.store(true, Ordering::SeqCst);
        }
        if dirty_m {
            self.infra.dirty_mission.store(true, Ordering::SeqCst);
        }
        if dirty_o || dirty_m {
            self.infra.last_dirty_ms.store(now_ms(), Ordering::SeqCst);
        }
    }

    fn tick_refresh_coalescer(&self) {
        if self.toast_visible.get() && now_ms() >= self.infra.toast_expire_ms.load(Ordering::SeqCst) {
            self.toast_visible.set(false);
        }
        let last = self.infra.last_dirty_ms.load(Ordering::SeqCst);
        let elapsed = now_ms().saturating_sub(last);
        let dirty_o = self.infra.dirty_overview.load(Ordering::SeqCst);
        let dirty_m = self.infra.dirty_mission.load(Ordering::SeqCst);
        if !(dirty_o || dirty_m) || elapsed < 220 {
            return;
        }
        if dirty_o {
            self.infra.dirty_overview.store(false, Ordering::SeqCst);
            self.refresh_overview_quiet();
            self.refresh_gates_quiet();
        }
        if dirty_m {
            self.infra.dirty_mission.store(false, Ordering::SeqCst);
            if !self.selected_id.get().is_empty() {
                self.refresh_ledger();
                self.load_timeline();
            }
            if self.active_tab.get() == "pool" {
                self.refresh_resources();
                self.load_mobile_runs_task();
            }
        }
    }

    pub fn local_socket_path(&self) -> String {
        self.infra.local_socket.lock().unwrap().clone()
    }

    pub fn connect_local(&self, socket_path: &str) {
        let path = if socket_path.trim().is_empty() {
            default_local_socket()
        } else {
            socket_path.trim().to_string()
        };
        *self.infra.local_socket.lock().unwrap() = path.clone();
        self.local_socket_input.set(path.clone());

        let tx = self.infra.push_tx.clone();
        let tx_status = self.infra.push_tx.clone();
        let tx_open = self.infra.push_tx.clone();
        let push_cb: PushCallback = Arc::new(move |channel, data| {
            let _ = tx.send((channel, data));
        });
        let status_cb: StatusCallback = Arc::new(move |connected| {
            let _ = tx_status.send(("wb_nsh_status".to_string(), json!({"connected": connected})));
        });
        let open_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = tx_open.send(("wb_nsh_open".to_string(), json!({})));
        });
        let client = UdsClient::new(path.clone(), status_cb, push_cb, open_cb);
        let tr: Arc<dyn RpcTransport> = client.clone();
        self.infra.local_client.lock().unwrap().replace(client);
        self.infra.transport.lock().unwrap().replace(tr);
        self.conn_mode.set("uds".to_string());
        self.conn_endpoint.set(path);
        self.active_scopes.set("本机全权 (local UDS)".to_string());
        self.infra.last_dirty_ms.store(now_ms().saturating_sub(1000), Ordering::SeqCst);
        self.mark_dirty(true);
        self.refresh_all();
    }

    pub fn connect_remote(&self) {
        let raw_url = self.remote_url.get().trim().to_string();
        let token = self.remote_token.get().trim().to_string();
        if raw_url.is_empty() || token.is_empty() {
            self.set_notice("远程连接需要填写 wss:// 地址与 Token（可点下方一键签发 Token）", "warn");
            return;
        }
        let ca_path = self.remote_ca_path.get().trim().to_string();
        let ca_pem = if ca_path.is_empty() {
            None
        } else {
            match std::fs::read(&ca_path) {
                Ok(b) => Some(b),
                Err(e) => {
                    self.set_notice(format!("读取 CA 证书失败: {e}"), "bad");
                    return;
                }
            }
        };
        let tx = self.infra.push_tx.clone();
        let tx_status = self.infra.push_tx.clone();
        let tx_open = self.infra.push_tx.clone();
        let push_cb: PushCallback = Arc::new(move |channel, data| {
            let _ = tx.send((channel, data));
        });
        let status_cb: StatusCallback = Arc::new(move |connected| {
            let _ = tx_status.send(("wb_nsh_status".to_string(), json!({"connected": connected})));
        });
        let open_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = tx_open.send(("wb_nsh_open".to_string(), json!({})));
        });
        match WsClient::new(
            &raw_url,
            &token,
            self.infra.dpop.clone(),
            ca_pem,
            self.remote_insecure.get(),
            status_cb,
            push_cb,
            open_cb,
        ) {
            Ok(ws) => {
                self.active_scopes.set("正在完成 DPoP 鉴权…".to_string());
                let tr: Arc<dyn RpcTransport> = ws;
                self.infra.transport.lock().unwrap().replace(tr);
                self.conn_mode.set("wss".to_string());
                self.conn_endpoint.set(raw_url);
                self.set_notice("正在连接远程服务器并完成 DPoP 设备绑定鉴权…", "info");
                self.mark_dirty(true);
                self.refresh_remote_scopes_later();
            }
            Err(e) => self.set_notice(format!("创建远程连接失败: {e}"), "bad"),
        }
    }

    fn refresh_remote_scopes_later(&self) {
        let st = self.clone();
        spawn(async move {
            for _ in 0..32 {
                timer(Duration::from_millis(250)).await;
                if let Some(tr) = st.transport() {
                    if tr.is_connected() {
                        st.connected.set(true);
                        let sc = tr.scopes();
                        st.active_scopes.set(if sc.is_empty() {
                            "已鉴权（服务器未返回 scope 列表）".to_string()
                        } else {
                            sc.join(", ")
                        });
                        st.set_notice("远程 WSS 已连接并完成 DPoP 设备绑定鉴权", "ok");
                        st.refresh_all();
                        return;
                    }
                }
            }
            st.set_notice("远程连接尚未完成鉴权（检查地址、CA 证书与 Token 是否匹配设备公钥）", "warn");
        });
    }

    pub fn refresh_all(&self) {
        self.refresh_overview();
        self.refresh_gates_quiet();
        if !self.selected_id.get().is_empty() {
            self.refresh_ledger();
            self.load_timeline();
            self.load_diff();
        }
        match self.active_tab.get().as_str() {
            "pool" => {
                self.refresh_resources();
                self.load_mobile_devices();
                self.load_recent_mobile_runs();
            }
            "mr" => self.load_gitlab_config_and_mrs(),
            "code" => self.ensure_code_loaded(),
            "settings" => self.load_gitlab_settings(),
            _ => {}
        }
    }

    pub fn rpc_do<T, F>(&self, method: &str, params: Value, timeout_secs: u64, apply: F)
    where
        T: DeserializeOwned + 'static,
        F: FnOnce(Store, T) + 'static,
    {
        let Some(tr) = self.transport() else {
            self.set_notice("尚未配置 Server 连接", "bad");
            return;
        };
        let method_s = method.to_string();
        let method_err = method.to_string();
        let st = self.clone();
        spawn(async move {
            let join = blocking(move || tr.call(&method_s, params, Duration::from_secs(timeout_secs))).await;
            match join {
                Ok(Ok(v)) => match serde_json::from_value::<T>(v) {
                    Ok(val) => apply(st, val),
                    Err(e) => {
                        st.connected.set(true);
                        st.set_notice(format!("{method_err} 响应解析失败: {e}"), "bad");
                    }
                },
                Ok(Err(e)) => st.set_notice(format!("{method_err}: {e}"), "bad"),
                Err(e) => st.set_notice(format!("后台任务异常: {e}"), "bad"),
            }
        });
    }

    pub fn rpc_silent<T, F>(&self, method: &str, params: Value, timeout_secs: u64, apply: F)
    where
        T: DeserializeOwned + 'static,
        F: FnOnce(Store, Result<T, RpcError>) + 'static,
    {
        let Some(tr) = self.transport() else {
            apply(self.clone(), Err(RpcError::new("BRIDGE_UNAVAILABLE", "未连接")));
            return;
        };
        let method_s = method.to_string();
        let st = self.clone();
        spawn(async move {
            let join = blocking(move || tr.call(&method_s, params, Duration::from_secs(timeout_secs))).await;
            let out = match join {
                Ok(Ok(v)) => serde_json::from_value::<T>(v).map_err(|e| RpcError::new("DECODE_ERROR", e.to_string())),
                Ok(Err(e)) => Err(e),
                Err(e) => Err(RpcError::new("JOIN_ERROR", e.to_string())),
            };
            apply(st, out);
        });
    }

    pub fn refresh_overview(&self) {
        self.rpc_silent::<Overview, _>("workbench.overview", json!({"limit": 100}), 15, |st, res| {
            match res {
                Ok(ov) => {
                    st.connected.set(true);
                    st.infra.dirty_overview.store(false, Ordering::SeqCst);
                    let has_sel = !st.selected_id.get().is_empty();
                    let sel_exists = has_sel && ov.missions.iter().any(|m| m.id == st.selected_id.get());
                    st.overview.set(ov);
                    if !has_sel || (!sel_exists && st.active_tab.get() == "task") {
                        let missions = &st.overview.get().missions;
                        if let Some(pick) = missions
                            .iter()
                            .find(|m| matches!(m.status.as_str(), "waiting_gate" | "running" | "repairing" | "verifying"))
                            .or_else(|| missions.first())
                        {
                            let id = pick.id.clone();
                            st.select_task(&id);
                        }
                    }
                }
                Err(e) => {
                    st.connected.set(false);
                    if st.overview.get().missions.is_empty() {
                        st.set_notice(format!("连接 Server 失败: {e}"), "bad");
                    }
                }
            }
        });
    }

    fn refresh_overview_quiet(&self) {
        self.refresh_overview();
    }

    pub fn refresh_gates(&self) {
        self.refresh_gates_quiet();
    }

    fn refresh_gates_quiet(&self) {
        self.rpc_silent::<Value, _>("gate.list", json!({"limit": 200}), 15, |st, res| {
            if let Ok(v) = res {
                let gates: Vec<Gate> = serde_json::from_value(v.get("gates").cloned().unwrap_or(json!([]))).unwrap_or_default();
                st.gates.set(gates);
            }
        });
    }

    pub fn refresh_ledger(&self) {
        let tid = self.selected_id.get();
        if tid.is_empty() {
            return;
        }
        let tid_check = tid.clone();
        self.rpc_silent::<Mission, _>("workbench.mission", json!({"taskId": tid}), 15, move |st, res| {
            if let Ok(m) = res {
                if st.selected_id.get() == tid_check {
                    st.ledger.set(m);
                    st.infra.dirty_mission.store(false, Ordering::SeqCst);
                }
            }
        });
    }

    pub fn load_timeline(&self) {
        let tid = self.selected_id.get();
        if tid.is_empty() {
            return;
        }
        let tid_check = tid.clone();
        self.rpc_silent::<Value, _>("context.events", json!({"taskId": tid, "limit": 160, "tail": true}), 15, move |st, res| {
            if let Ok(v) = res {
                if st.selected_id.get() != tid_check {
                    return;
                }
                let events: Vec<Value> = serde_json::from_value(v.get("events").cloned().unwrap_or(json!([]))).unwrap_or_default();
                st.timeline.set(build_timeline(&events));
            }
        });
    }

    pub fn select_task(&self, task_id: &str) {
        self.selected_id.set(task_id.to_string());
        self.active_tab.set("task".to_string());
        self.detail_tab.set("session".to_string());
        self.stream_text.set(String::new());
        self.diff_sel.set(0);
        self.mobile_sel_run.set(0);
        let m = self.ledger.get();
        if m.task.id != task_id {
            self.ledger.set(Mission::default());
        }
        self.timeline.set(Vec::new());
        self.refresh_ledger();
        self.load_timeline();
        self.load_diff();
        self.load_mobile_runs_task();
        self.refresh_gates();
        self.mark_dirty(false);
    }

    pub fn set_tab(&self, tab: &str) {
        self.active_tab.set(tab.to_string());
        match tab {
            "task" => {
                self.refresh_overview();
                if !self.selected_id.get().is_empty() {
                    self.refresh_ledger();
                    self.load_timeline();
                    self.load_diff();
                }
            }
            "board" => self.refresh_overview(),
            "pool" => {
                self.refresh_resources();
                self.load_mobile_devices();
                self.load_recent_mobile_runs();
            }
            "mr" => self.load_gitlab_config_and_mrs(),
            "code" => self.ensure_code_loaded(),
            "settings" => self.load_gitlab_settings(),
            _ => {}
        }
    }

    pub fn set_detail_tab(&self, tab: &str) {
        self.detail_tab.set(tab.to_string());
        match tab {
            "changes" => self.load_diff(),
            "verify" => {
                self.load_mobile_runs_task();
                self.load_mobile_devices();
            }
            "session" => {
                self.refresh_ledger();
                self.load_timeline();
            }
            _ => {}
        }
    }

    pub fn resolve_gate(&self, gate_id: &str, choice: &str, digest: &str, revision: i64) {
        self.busy_gate.set(gate_id.to_string());
        let mut p = json!({ "gateId": gate_id, "choice": choice });
        if !digest.is_empty() {
            p["actionDigest"] = json!(digest);
        }
        if revision > 0 {
            p["expectedRevision"] = json!(revision);
        }
        let gate_key = gate_id.to_string();
        let choice_owned = choice.to_string();
        let digest_owned = digest.to_string();
        let st = self.clone();
        let Some(tr) = self.transport() else {
            self.busy_gate.set(String::new());
            return;
        };
        spawn(async move {
            let res = blocking(move || tr.call("gate.resolve", p, Duration::from_secs(20))).await;
            st.busy_gate.set(String::new());
            match res {
                Ok(Ok(_)) => {
                    st.set_notice(format!("门禁已裁决（{choice_owned}）"), "ok");
                    st.refresh_overview();
                    st.refresh_gates();
                    st.refresh_ledger();
                    st.load_timeline();
                }
                Ok(Err(e)) => {
                    let msg = format!("{} {}", e.code, e.message).to_lowercase();
                    if msg.contains("step_up") || msg.contains("step-up") || msg.contains("elevated") {
                        *st.infra.pending_gate.lock().unwrap() = Some(PendingGate {
                            gate_id: gate_key,
                            choice: choice_owned,
                            digest: digest_owned,
                            revision,
                        });
                        st.step_up_code.set(String::new());
                        st.step_up_error.set(String::new());
                        st.step_up_open.set(true);
                        st.set_notice("远程高危门禁需 TOTP 二次提权，请输入 6 位验证码", "warn");
                    } else {
                        st.set_notice(format!("门禁裁决失败: {e}"), "bad");
                    }
                }
                Err(e) => st.set_notice(format!("门禁任务异常: {e}"), "bad"),
            }
        });
    }

    pub fn submit_step_up(&self) {
        let code = self.step_up_code.get().trim().to_string();
        if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
            self.step_up_error.set("请输入 6 位数字 TOTP 验证码".to_string());
            return;
        }
        if self.step_up_busy.get() {
            return;
        }
        let Some(tr) = self.transport() else {
            self.step_up_error.set("当前无活动连接".to_string());
            return;
        };
        self.step_up_busy.set(true);
        self.step_up_error.set(String::new());
        let jwk = self.infra.dpop.public_jwk_value();
        let st = self.clone();
        spawn(async move {
            let res = blocking(move || tr.step_up(&code, jwk)).await;
            st.step_up_busy.set(false);
            match res {
                Ok(Ok(scopes)) => {
                    if !scopes.is_empty() {
                        st.active_scopes.set(scopes.join(", "));
                    }
                    st.step_up_open.set(false);
                    st.set_notice("提权成功（5 分钟有效），正在重试刚才的门禁操作…", "ok");
                    let pending = st.infra.pending_gate.lock().unwrap().take();
                    if let Some(p) = pending {
                        st.resolve_gate(&p.gate_id, &p.choice, &p.digest, p.revision);
                    }
                }
                Ok(Err(e)) => st.step_up_error.set(format!("提权失败（TOTP 错误或服务器未配置密钥）: {e}")),
                Err(e) => st.step_up_error.set(format!("提权异常: {e}")),
            }
        });
    }

    pub fn cancel_task(&self, task_id: &str) {
        if task_id.is_empty() {
            return;
        }
        let tid = task_id.to_string();
        self.rpc_do::<Value, _>("task.cancel", json!({"taskId": tid}), 15, |st, _| {
            st.set_notice("已请求取消任务", "info");
            st.refresh_overview();
            st.refresh_ledger();
        });
    }

    pub fn pause_or_resume_task(&self, task_id: &str, pause: bool) {
        let method = if pause { "task.pause" } else { "task.resume" };
        self.rpc_silent::<Value, _>(method, json!({"taskId": task_id}), 15, |st, res| {
            if let Err(e) = res {
                st.set_notice(format!("操作失败: {e}"), "bad");
            } else {
                st.refresh_overview();
                st.refresh_ledger();
            }
        });
    }

    pub fn submit_steer(&self) {
        let tid = self.selected_id.get();
        let text = self.steer_text.get().trim().to_string();
        if tid.is_empty() || text.is_empty() {
            self.set_notice("插话前请先选择任务并填写内容", "warn");
            return;
        }
        let mode = self.steer_mode.get();
        let mode = if mode.is_empty() { "auto".to_string() } else { mode };
        self.rpc_do::<Value, _>("prompt.submit", json!({"taskId": tid, "text": text, "mode": mode}), 20, |st, res| {
            let status = res.get("status").and_then(Value::as_str).unwrap_or("ok").to_string();
            st.steer_text.set(String::new());
            st.set_notice(format!("插话已送达 Core 仲裁（{status}）"), "ok");
            st.refresh_ledger();
            st.load_timeline();
        });
    }

    pub fn switch_harness(&self, target: &str) {
        let tid = self.selected_id.get();
        if tid.is_empty() {
            return;
        }
        let target_s = target.to_string();
        self.rpc_do::<Value, _>(
            "thread.switchDriver",
            json!({"taskId": tid, "targetDriverKind": target}),
            30,
            move |st, _| {
                st.set_notice(format!("已切换到 {target_s} 并交接上下文胶囊"), "ok");
                st.refresh_ledger();
                st.load_timeline();
            },
        );
    }

    pub fn open_composer(&self) {
        self.launch_busy.set(false);
        self.composer_open.set(true);
        if self.launch_cwd.get().is_empty() {
            let cwd = self.ledger.get().task.effective_cwd;
            if !cwd.is_empty() {
                self.launch_cwd.set(cwd);
            }
        }
    }

    pub fn build_launch_params(&self, goal: &str, mode: &str) -> Value {
        let mut m = if mode.is_empty() || mode == "auto" { "autonomy".to_string() } else { mode.to_string() };
        if m != "autonomy" && m != "workflow" && m != "session" {
            m = "autonomy".to_string();
        }
        let acp = self.launch_acp_cmd.get().trim().to_string();
        let mut driver = self.launch_driver.get().trim().to_string();
        if driver.is_empty() {
            driver = "omp-rpc".to_string();
        }
        let driver_kind = if !acp.is_empty() { format!("acp:{acp}") } else { driver };
        let mut p = json!({
            "goal": goal,
            "mode": m,
            "driverKind": driver_kind,
            "isolationMode": self.launch_iso.get(),
            "autonomyProfile": self.launch_auto.get(),
            "idempotencyKey": format!("nsh-{}", now_ms()),
        });
        let cwd = self.launch_cwd.get().trim().to_string();
        if !cwd.is_empty() {
            p["cwd"] = json!(cwd);
        }
        let vc = split_verify_commands(&self.launch_verify.get());
        if !vc.is_empty() {
            p["verifyCommands"] = json!(vc);
        }
        let pp = split_verify_commands(&self.launch_protected.get());
        if !pp.is_empty() {
            p["protectedPaths"] = json!(pp);
        }
        if let Ok(ma) = self.launch_max_attempts.get().trim().parse::<i64>() {
            if ma > 0 {
                p["maxAttempts"] = json!(ma.clamp(1, 20));
            }
        }
        if let Ok(budget) = self.launch_budget.get().trim().parse::<f64>() {
            if budget > 0.0 {
                p["budgetUsd"] = json!(budget);
            }
        }
        if self.launch_mobile_on.get() {
            let plat = self.launch_mobile_plat.get();
            let plat = if plat.is_empty() { "ios" } else { plat.as_str() };
            p["mobile"] = json!({
                "platform": plat,
                "steps": build_mobile_steps_from_text(&self.launch_mobile_assert.get(), ""),
            });
        }
        p
    }

    pub fn launch_from_composer(&self) {
        let goal = self.launch_goal.get().trim().to_string();
        if goal.is_empty() {
            self.set_notice("请先输入任务目标（Goal）", "bad");
            return;
        }
        if self.launch_busy.get() {
            return;
        }
        self.launch_busy.set(true);
        let params = self.build_launch_params(&goal, &self.launch_mode.get());
        self.rpc_silent::<LaunchResult, _>("workbench.launch", params, 30, |st, res| {
            st.launch_busy.set(false);
            match res {
                Ok(r) => {
                    st.composer_open.set(false);
                    st.launch_goal.set(String::new());
                    st.omni_open.set(false);
                    st.select_task(&r.task_id);
                    st.set_notice(format!("任务已启动：{}（进入 Super-agent 自主闭环）", r.task_id), "ok");
                }
                Err(e) => st.set_notice(format!("发起失败: {e}"), "bad"),
            }
        });
    }

    pub fn launch_omni(&self) {
        let goal = self.omni_goal.get().trim().to_string();
        if goal.is_empty() {
            self.set_notice("请填写任务目标后再快速派发", "warn");
            return;
        }
        let params = self.build_launch_params(&goal, &self.omni_mode.get());
        let warroom = self.omni_warroom.get();
        self.rpc_do::<LaunchResult, _>("workbench.launch", params, 30, move |st, r| {
            st.omni_open.set(false);
            st.omni_goal.set(String::new());
            st.select_task(&r.task_id);
            if warroom {
                st.set_notice(format!("已派发 {}；可在终端执行 wb omni-warroom {} 开启 Tern 作战室", r.task_id, r.task_id), "ok");
            } else {
                st.set_notice(format!("已派发任务 {}", r.task_id), "ok");
            }
        });
    }

    pub fn load_diff(&self) {
        self.load_diff_for(&self.selected_id.get());
    }

    pub fn load_diff_for(&self, task_id: &str) {
        let mut p = json!({});
        if !task_id.is_empty() {
            p["taskId"] = json!(task_id);
        } else {
            let cwd = self.launch_cwd.get();
            if cwd.trim().is_empty() {
                return;
            }
            p["cwd"] = json!(cwd);
        }
        self.diff_loading.set(true);
        self.rpc_silent::<DiffResponse, _>("repo.diff", p, 30, |st, res| {
            st.diff_loading.set(false);
            match res {
                Ok(d) => {
                    if st.diff_sel.get() >= d.files.len() {
                        st.diff_sel.set(0);
                    }
                    let label = if d.files.is_empty() {
                        "工作区干净 · 无未提交差异".to_string()
                    } else {
                        format!("+{}   -{}", d.summary.additions, d.summary.deletions)
                    };
                    let prev_path = st.diff_files.get().get(st.diff_sel.get()).map(|f| f.path.clone());
                    let mut files = d.files;
                    files.sort_by(|a, b| {
                        let a_dot = a.path.rsplit('/').next().unwrap_or("").starts_with('.');
                        let b_dot = b.path.rsplit('/').next().unwrap_or("").starts_with('.');
                        a_dot.cmp(&b_dot).then_with(|| a.path.cmp(&b.path))
                    });
                    let next_sel = prev_path
                        .and_then(|p| files.iter().position(|f| f.path == p))
                        .unwrap_or(0);
                    st.diff_sel.set(next_sel);
                    st.diff_files.set(files);
                    st.diff_patch.set(d.patch);
                    st.diff_summary.set(label);
                }
                Err(e) => st.set_notice(format!("加载 Diff 失败: {e}"), "bad"),
            }
        });
    }

    pub fn open_diff_for_task(&self, task_id: &str) {
        if !task_id.is_empty() {
            self.selected_id.set(task_id.to_string());
        }
        self.active_tab.set("task".to_string());
        self.detail_tab.set("changes".to_string());
        self.load_diff_for(&self.selected_id.get());
    }

    pub fn preview_capsule(&self) {
        let tid = self.selected_id.get();
        if tid.is_empty() {
            return;
        }
        let driver = self.capsule_driver.get();
        let driver = if driver.is_empty() { "omp-rpc".to_string() } else { driver };
        self.capsule_loading.set(true);
        self.rpc_silent::<Value, _>(
            "context.preview",
            json!({"taskId": tid, "targetDriverKind": driver}),
            20,
            |st, res| {
                st.capsule_loading.set(false);
                match res {
                    Ok(v) => {
                        let md = v.get("summaryMarkdown").and_then(Value::as_str).unwrap_or("").to_string();
                        let est = v.get("estimatedTokens").and_then(Value::as_i64).unwrap_or(0);
                        let omit = v.get("omittedCount").and_then(Value::as_i64).unwrap_or(0);
                        st.capsule_md.set(md);
                        st.capsule_meta.set(format!("估算 {est} tokens · 省略 {omit} 条早期历史"));
                    }
                    Err(e) => st.set_notice(format!("胶囊预览失败: {e}"), "bad"),
                }
            },
        );
    }

    pub fn refresh_resources(&self) {
        self.rpc_silent::<Resources, _>("workbench.resources", json!({}), 15, |st, res| {
            if let Ok(r) = res {
                st.resources.set(r);
            }
        });
    }

    pub fn import_pool(&self) {
        let p = self.pool_path.get().trim().to_string();
        if p.is_empty() {
            self.set_notice("请输入要导入的本地目录路径（如 /Users/you/Git/FutuClient1）", "warn");
            return;
        }
        self.rpc_do::<Value, _>("pool.import", json!({"paths": [p]}), 20, |st, _| {
            st.pool_path.set(String::new());
            st.set_notice("已导入目录池槽位", "ok");
            st.refresh_resources();
        });
    }

    pub fn load_mobile_devices(&self) {
        let pf = self.mobile_platform_filter.get();
        let p = if pf == "all" || pf.is_empty() { json!({}) } else { json!({"platform": pf}) };
        self.rpc_silent::<MobileDevicesResponse, _>("mobile.devices", p, 20, |st, res| {
            if let Ok(r) = res {
                st.mobile_devices.set(r.devices);
            }
        });
    }

    pub fn set_mobile_platform_filter(&self, pf: &str) {
        self.mobile_platform_filter.set(pf.to_string());
        self.load_mobile_devices();
    }

    pub fn boot_mobile(&self, key: &str) {
        let k = key.to_string();
        self.rpc_do::<Value, _>("mobile.boot", json!({"deviceKey": k}), 60, |st, _| {
            st.set_notice("模拟器已启动（无头模式，不弹 Simulator 窗口）", "ok");
            st.load_mobile_devices();
        });
    }

    pub fn shutdown_mobile(&self, key: &str) {
        let k = key.to_string();
        self.rpc_do::<Value, _>("mobile.shutdown", json!({"deviceKey": k}), 60, |st, _| {
            st.set_notice("模拟器已关闭", "ok");
            st.load_mobile_devices();
        });
    }

    pub fn load_mobile_runs_task(&self) {
        let tid = self.selected_id.get();
        if tid.is_empty() {
            return;
        }
        self.rpc_silent::<MobileRunsResponse, _>("mobile.runs", json!({"taskId": tid, "limit": 20}), 15, |st, res| {
            if let Ok(r) = res {
                st.mobile_runs.set(r.runs.clone());
                st.pick_first_screenshot(&r.runs);
            }
        });
    }

    pub fn load_recent_mobile_runs(&self) {
        self.rpc_silent::<MobileRunsResponse, _>("mobile.runs", json!({"limit": 30}), 15, |st, res| {
            if let Ok(r) = res {
                st.mobile_all_runs.set(r.runs);
            }
        });
    }

    fn pick_first_screenshot(&self, runs: &[MobileRun]) {
        for r in runs {
            if let Some(path) = r.screenshots.first() {
                if self.mobile_shot_uri.get().is_empty() {
                    self.select_mobile_shot(path);
                }
                return;
            }
        }
    }

    pub fn select_mobile_run(&self, idx: usize, from_all: bool) {
        let runs = if from_all { self.mobile_all_runs.get() } else { self.mobile_runs.get() };
        if let Some(r) = runs.get(idx) {
            self.mobile_sel_run.set(idx);
            if let Some(path) = r.screenshots.first() {
                self.select_mobile_shot(path);
            } else {
                self.mobile_shot_uri.set(String::new());
            }
        }
    }

    pub fn select_mobile_shot(&self, path: &str) {
        let p = path.to_string();
        self.rpc_silent::<Value, _>("mobile.artifact", json!({"path": p}), 20, |st, res| {
            match res {
                Ok(v) => {
                    let b64 = v.get("base64").and_then(Value::as_str).unwrap_or("");
                    match STANDARD.decode(b64) {
                        Ok(bytes) => {
                            let h = Sha256::digest(&bytes);
                            let dir = std::env::temp_dir().join("wb-nsh-shots");
                            let _ = std::fs::create_dir_all(&dir);
                            let file = dir.join(format!("shot-{}.png", hex::encode(&h[..8])));
                            if std::fs::write(&file, &bytes).is_ok() {
                                st.mobile_shot_uri.set(format!("file://{}", file.to_string_lossy()));
                            }
                        }
                        Err(_) => st.set_notice("截图 base64 解码失败", "bad"),
                    }
                }
                Err(e) => st.set_notice(format!("加载截图失败: {e}"), "bad"),
            }
        });
    }

    pub fn run_adhoc_mobile_verify(&self, cwd: &str, platform: &str, assert_text: &str, steps_text: &str) {
        let cwd_s = if cwd.trim().is_empty() { self.launch_cwd.get().trim().to_string() } else { cwd.trim().to_string() };
        if cwd_s.is_empty() {
            self.set_notice("请先填写移动工程目录（cwd）", "warn");
            return;
        }
        let plat = if platform == "android" { "android" } else { "ios" };
        let p = json!({
            "background": true,
            "cwd": cwd_s,
            "spec": {
                "platform": plat,
                "skipBuild": false,
                "steps": build_mobile_steps_from_text(assert_text, steps_text),
            }
        });
        self.mobile_busy.set(true);
        self.rpc_do::<Value, _>("mobile.verify", p, 35, |st, _| {
            st.mobile_busy.set(false);
            st.set_notice("移动验证已在后台开始：自动申请设备、构建装机并执行 UI 步骤", "ok");
            st.schedule_mobile_refresh();
        });
    }

    pub fn run_mobile_for_task(&self) {
        let tid = self.selected_id.get();
        if tid.is_empty() {
            self.set_notice("请先选择任务", "warn");
            return;
        }
        let pf = self.mobile_platform_filter.get();
        let plat = if pf == "android" { "android" } else { "ios" };
        let p = json!({
            "taskId": tid,
            "background": true,
            "spec": {
                "platform": plat,
                "skipBuild": false,
                "steps": [{"action": "screenshot", "label": "launched_screen"}]
            }
        });
        self.rpc_do::<Value, _>("mobile.verify", p, 35, |st, _| {
            st.set_notice("已在后台启动移动构建、安装、启动与截图流程", "ok");
            st.schedule_mobile_refresh();
        });
    }

    fn schedule_mobile_refresh(&self) {
        let st = self.clone();
        spawn(async move {
            for _ in 0..4 {
                timer(Duration::from_secs(4)).await;
                st.load_mobile_runs_task();
                st.load_recent_mobile_runs();
            }
        });
    }

    pub fn load_gitlab_config_and_mrs(&self) {
        self.load_gitlab_settings();
        if self.mr_project_id.get().is_empty() {
            self.rpc_silent::<Value, _>("settings.get", json!({"key": "gitlab.projectId"}), 10, |st, res| {
                if let Ok(v) = res {
                    if let Some(s) = v.get("value").and_then(Value::as_str) {
                        if !s.is_empty() && st.mr_project_id.get().is_empty() {
                            st.mr_project_id.set(s.to_string());
                        }
                    }
                }
            });
        }
    }

    pub fn load_gitlab_mrs(&self) {
        let pid = self.mr_project_id.get().trim().to_string();
        if pid.is_empty() {
            self.set_notice("请先输入 GitLab 项目 ID（可用「搜索项目」查找）", "warn");
            return;
        }
        let st_clone = self.clone();
        self.rpc_do::<Value, _>("settings.set", json!({"key": "gitlab.projectId", "value": pid}), 10, move |_s, _| {
            let _ = &st_clone;
        });
        let state_f = self.mr_state_filter.get();
        self.mr_loading.set(true);
        self.rpc_silent::<MRListResponse, _>("gitlab.listMrs", json!({"projectId": pid, "state": state_f}), 40, |st, res| {
            st.mr_loading.set(false);
            match res {
                Ok(r) => {
                    let first_iid = r.mrs.first().map(|m| m.iid);
                    st.mr_list.set(r.mrs);
                    if let Some(iid) = first_iid {
                        st.select_mr(iid);
                    } else {
                        st.mr_sel.set(0);
                        st.mr_files.set(Vec::new());
                        st.mr_detail.set(MRItem::default());
                    }
                }
                Err(e) => st.set_notice(format!("获取 MR 列表失败: {e}"), "bad"),
            }
        });
    }

    pub fn search_gitlab_projects(&self) {
        let q = self.mr_search.get();
        self.mr_loading.set(true);
        self.rpc_silent::<GitLabProjectsResponse, _>("gitlab.listProjects", json!({"search": q}), 40, |st, res| {
            st.mr_loading.set(false);
            match res {
                Ok(r) => {
                    if r.projects.is_empty() {
                        st.set_notice("未找到相关项目（检查 GitLab 地址与 Token 配置）", "info");
                    }
                    st.mr_projects.set(r.projects);
                }
                Err(e) => st.set_notice(format!("搜索 GitLab 项目失败: {e}"), "bad"),
            }
        });
    }

    pub fn select_mr(&self, iid: i64) {
        let pid = self.mr_project_id.get().trim().to_string();
        self.mr_sel.set(iid);
        self.mr_diff_sel.set(0);
        self.rpc_silent::<MRItem, _>("gitlab.getMr", json!({"projectId": pid, "iid": iid}), 35, |st, res| {
            if let Ok(m) = res {
                st.mr_detail.set(m);
            }
        });
        self.rpc_silent::<Value, _>("gitlab.getMrDiff", json!({"projectId": pid, "iid": iid}), 60, |st, res| {
            if let Ok(v) = res {
                let files: Vec<DiffFile> = serde_json::from_value(v.get("files").cloned().unwrap_or(json!([]))).unwrap_or_default();
                st.mr_files.set(files);
                st.mr_diff_sel.set(0);
            }
        });
    }

    pub fn open_draft_mr(&self) {
        self.mr_draft_result.set(String::new());
        if self.mr_draft_source.get().is_empty() {
            if let Some(sel) = self.mr_list.get().into_iter().find(|m| m.iid == self.mr_sel.get()) {
                self.mr_draft_source.set(sel.source_branch);
            }
        }
        self.mr_draft_open.set(true);
    }

    pub fn create_draft_mr(&self) {
        if self.mr_draft_busy.get() {
            return;
        }
        let pid = self.mr_project_id.get().trim().to_string();
        let sb = self.mr_draft_source.get().trim().to_string();
        if pid.is_empty() || sb.is_empty() {
            self.mr_draft_result.set("项目 ID 与源分支不能为空".to_string());
            return;
        }
        self.mr_draft_busy.set(true);
        let p = json!({
            "projectId": pid,
            "sourceBranch": sb,
            "targetBranch": self.mr_draft_target.get(),
            "title": self.mr_draft_title.get(),
            "description": self.mr_draft_desc.get(),
        });
        self.rpc_silent::<Value, _>("gitlab.createDraftMr", p, 40, |st, res| {
            st.mr_draft_busy.set(false);
            match res {
                Ok(v) => {
                    let iid = v.get("iid").and_then(Value::as_i64).unwrap_or(0);
                    let url = v.get("webUrl").and_then(Value::as_str).unwrap_or("");
                    st.mr_draft_result.set(format!("已创建 Draft MR !{iid}  {url}"));
                    st.load_gitlab_mrs();
                }
                Err(e) => st.mr_draft_result.set(format!("创建失败: {e}")),
            }
        });
    }

    pub fn ensure_code_loaded(&self) {
        if self.code_root.get().is_empty() {
            self.open_code_root("");
        } else {
            self.load_code_tree(&self.code_subdir.get());
        }
    }

    pub fn open_code_root(&self, path: &str) {
        let mut p = path.trim().to_string();
        if p.is_empty() {
            let t = self.ledger.get().task;
            p = if !t.effective_cwd.is_empty() { t.effective_cwd } else { t.cwd };
            if p.is_empty() {
                p = self.launch_cwd.get();
            }
        }
        if p.is_empty() {
            self.set_notice("请输入要浏览的工程目录路径（或先选择一个任务）", "warn");
            return;
        }
        self.code_root.set(p.clone());
        self.code_root_input.set(p);
        self.code_subdir.set(String::new());
        self.code_sel_path.set(String::new());
        self.code_file_content.set(String::new());
        self.load_code_tree("");
    }

    pub fn load_code_tree(&self, subdir: &str) {
        let root = self.code_root.get();
        if root.is_empty() {
            return;
        }
        self.code_loading.set(true);
        let sub = subdir.to_string();
        self.rpc_silent::<RepoTree, _>("repo.tree", json!({"cwd": root, "subdir": sub, "limit": 500}), 20, |st, res| {
            st.code_loading.set(false);
            match res {
                Ok(t) => {
                    st.code_err.set(String::new());
                    st.code_subdir.set(t.subdir.clone());
                    st.code_parent.set(t.parent.unwrap_or_default());
                    st.code_entries.set(t.entries);
                }
                Err(e) => st.code_err.set(e.to_string()),
            }
        });
    }

    pub fn enter_code_entry(&self, e: &RepoEntry) {
        if e.is_dir {
            self.load_code_tree(&e.path);
        } else {
            self.select_code_file(&e.path);
        }
    }

    pub fn select_code_file(&self, rel_path: &str) {
        let root = self.code_root.get();
        self.code_sel_path.set(rel_path.to_string());
        self.code_loading.set(true);
        self.rpc_silent::<RepoFile, _>("repo.file", json!({"cwd": root, "path": rel_path}), 25, |st, res| {
            st.code_loading.set(false);
            match res {
                Ok(f) => {
                    let trunc = if f.truncated { "（已截断）" } else { "" };
                    st.code_file_info.set(format!("{} 行 · {} bytes {}", f.lines, f.total_bytes, trunc));
                    st.code_file_content.set(f.content);
                    st.code_err.set(String::new());
                }
                Err(e) => st.set_notice(format!("读取文件失败: {e}"), "bad"),
            }
        });
    }

    pub fn load_gitlab_settings(&self) {
        self.rpc_silent::<GitLabConfig, _>("gitlab.getConfig", json!({}), 15, |st, res| {
            if let Ok(cfg) = res {
                let status = format!("当前状态：baseUrl={}，已配置 Token={}（来源 {}）", cfg.base_url, cfg.has_token, cfg.token_source);
                st.gl_base_url.set(cfg.base_url.clone());
                st.gl_status.set(status);
                st.gitlab_config.set(cfg);
            }
        });
    }

    pub fn save_gitlab_settings(&self) {
        if self.gl_busy.get() {
            return;
        }
        let base = self.gl_base_url.get().trim().to_string();
        let tok = self.gl_token.get();
        self.gl_busy.set(true);
        let mut p = json!({});
        if !base.is_empty() {
            p["baseUrl"] = json!(base);
        }
        if !tok.is_empty() {
            p["token"] = json!(tok);
        }
        self.rpc_silent::<GitLabConfig, _>("gitlab.setConfig", p, 15, |st, res| {
            st.gl_busy.set(false);
            match res {
                Ok(cfg) => {
                    st.gl_token.set(String::new());
                    st.gl_status.set(format!("已保存（Token 写入 0600 文件，不进 SQLite）。当前 hasToken={}", cfg.has_token));
                    st.gitlab_config.set(cfg);
                }
                Err(e) => st.gl_status.set(format!("保存失败（仅允许在本机 UDS 配置凭证）: {e}")),
            }
        });
    }

    pub fn test_gitlab_connection(&self) {
        self.gl_status.set("正在测试 GitLab 连接…".to_string());
        self.rpc_silent::<Value, _>("gitlab.testConnection", json!({}), 25, |st, res| {
            match res {
                Ok(_) => st.gl_status.set("GitLab 连接测试成功（认证与地址均可用）".to_string()),
                Err(e) => st.gl_status.set(format!("连接失败: {e}")),
            }
        });
    }

    pub fn mint_remote_token(&self) {
        if self.mint_busy.get() {
            return;
        }
        let preset = self.mint_preset.get();
        let scopes: Vec<&str> = if preset == "readonly" {
            vec!["task:read", "gate:read"]
        } else {
            vec!["task:read", "gate:read", "task:submit", "gate:resolve"]
        };
        let jwk = self.infra.dpop.public_jwk_value();
        let jkt = self.infra.dpop.thumbprint();
        let sock = self.local_socket_path();
        self.mint_busy.set(true);
        self.mint_status.set("正在通过本机 UDS 签发绑定设备公钥的远程 Token…".to_string());
        let st = self.clone();
        spawn(async move {
            let res = blocking(move || -> Result<Value, RpcError> {
                let one = UdsClient::new(sock, Arc::new(|_| {}), Arc::new(|_, _| {}), Arc::new(|| {}));
                let deadline = std::time::Instant::now() + Duration::from_secs(3);
                while !one.is_connected() && std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(50));
                }
                let r = one.call(
                    "auth.createToken",
                    json!({
                        "principalId": format!("desktop-{}", &jkt[..8.min(jkt.len())]),
                        "scopes": scopes,
                        "ttlMs": 7 * 24 * 3600 * 1000i64,
                        "jwk": jwk,
                    }),
                    Duration::from_secs(8),
                );
                one.close();
                r
            })
            .await;
            st.mint_busy.set(false);
            match res {
                Ok(Ok(v)) => {
                    let token = v.get("token").and_then(Value::as_str).unwrap_or("").to_string();
                    st.minted_token.set(token.clone());
                    st.remote_token.set(token);
                    st.mint_status.set("已生成 7 天有效、绑定本机公钥的 Token（已自动填入远程 Token 输入框）".to_string());
                }
                Ok(Err(e)) => st.mint_status.set(format!("签发失败（需在本机且 wb-server 运行中）: {e}")),
                Err(e) => st.mint_status.set(format!("签发异常: {e}")),
            }
        });
    }

    pub fn run_self_test_rpc(socket_path: &str) -> Result<Value, RpcError> {
        let client = UdsClient::new(socket_path, Arc::new(|_| {}), Arc::new(|_, _| {}), Arc::new(|| {}));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !client.is_connected() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let health: Value = call_typed(&*client, "system.health", json!({}), Duration::from_secs(5))?;
        let engine = health.get("engine").and_then(Value::as_str).unwrap_or("");
        if engine != "rust-wb-server" {
            return Err(RpcError::new("ENGINE_MISMATCH", format!("expected rust-wb-server, got {engine}")));
        }
        let ov: Overview = call_typed(&*client, "workbench.overview", json!({"limit": 10}), Duration::from_secs(5))?;
        let res: Resources = call_typed(&*client, "workbench.resources", json!({}), Duration::from_secs(10))?;
        let out = json!({
            "ok": true,
            "engine": engine,
            "pid": std::process::id(),
            "tasks": ov.missions.len(),
            "attention": ov.attention.total,
            "poolSlots": res.pool_slots.len(),
            "ui": "NSH (Native Shell) pure Rust, zero WebView, zero QuickJS",
        });
        client.close();
        Ok(out)
    }
}

pub fn default_local_socket() -> String {
    for key in ["WORKBENCH_CORE_SOCKET", "WB_CORE_SOCKET"] {
        if let Ok(v) = std::env::var(key) {
            if !v.is_empty() {
                return v;
            }
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    format!("{home}/.workbench/wb.sock")
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn pty_spawn(cwd: &str) -> Option<Arc<PtySession>> {
    PtySession::spawn_shell(cwd, 100, 30).ok()
}
