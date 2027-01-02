use super::*;
use workstation_desktop_core::{build_mint_remote_token_payload, reduce_mint_remote_token_result};

impl Store {
    pub fn select_settings_section(&self, section: &str) {
        self.settings.settings_section.set(section.to_string());
        if section == "allowlist" {
            self.load_policy_rules();
        } else if section == "gitlab" {
            self.load_gitlab_settings();
        } else if section == "mcp" {
            self.load_mcp_servers();
        }
    }

    pub fn open_settings_section(&self, section: &str) {
        self.settings.settings_section.set(section.to_string());
        self.set_tab("settings");
    }

    pub fn toggle_settings_advanced_protocol(&self) {
        let cur = self.settings.settings_advanced_protocol_open.get();
        self.settings.settings_advanced_protocol_open.set(!cur);
    }

    pub fn open_omni(&self) {
        self.omni.omni_open.set(true);
        self.close_composer();
    }

    pub fn open_pool_import(&self) {
        self.pool.pool_subtab.set("pool".to_string());
        self.set_tab("pool");
    }

    pub fn run_doctor(&self) {
        if self.settings.doctor_busy.get() {
            return;
        }
        self.settings.doctor_busy.set(true);
        self.settings.doctor_error.set(String::new());
        self.refresh_capabilities();
        self.rpc_silent::<DoctorReport, _>("doctor", json!({}), 12, |st, res| {
            st.settings.doctor_busy.set(false);
            match res {
                Ok(report) => {
                    st.settings.doctor_report.set(Some(report));
                }
                Err(e) => {
                    st.settings.doctor_report.set(None);
                    st.settings
                        .doctor_error
                        .set(format!("doctor 诊断失败: {e}"));
                }
            }
        });
        self.rpc_silent::<SystemHealth, _>("system.health", json!({}), 12, |st, res| match res {
            Ok(health) => {
                st.settings.doctor_health.set(Some(health));
            }
            Err(e) => {
                st.settings.doctor_health.set(None);
                if st.settings.doctor_error.get().is_empty() {
                    st.settings
                        .doctor_error
                        .set(format!("system.health 检查失败: {e}"));
                }
            }
        });
    }

    pub fn load_gitlab_settings(&self) {
        self.rpc_silent::<GitLabConfig, _>("gitlab.getConfig", json!({}), 15, |st, res| {
            if let Ok(cfg) = res {
                let token_state = if cfg.has_token {
                    "已配置"
                } else {
                    "未配置"
                };
                let source_label = crate::ui_copy::gitlab_token_source_label(&cfg.token_source);
                let base_display = if cfg.base_url.trim().is_empty() {
                    "未设置"
                } else {
                    cfg.base_url.trim()
                };
                let status = format!(
                    "当前地址：{base_display} · 访问令牌：{token_state}（来源：{source_label}）"
                );
                st.settings.gl_base_url.set(cfg.base_url.clone());
                st.settings.gl_status.set(status);
                st.mr.gitlab_config.set(cfg);
            }
        });
    }

    pub fn save_gitlab_settings(&self) {
        if self.settings.gl_busy.get() {
            return;
        }
        let base = self.settings.gl_base_url.get().trim().to_string();
        let tok = self.settings.gl_token.get();
        self.settings.gl_busy.set(true);
        let mut p = json!({});
        if !base.is_empty() {
            p["baseUrl"] = json!(base);
        }
        if !tok.is_empty() {
            p["token"] = json!(tok);
        }
        self.rpc_silent::<GitLabConfig, _>("gitlab.setConfig", p, 15, |st, res| {
            st.settings.gl_busy.set(false);
            match res {
                Ok(cfg) => {
                    st.settings.gl_token.set(String::new());
                    st.settings.gl_status.set(format!(
                        "{}（Token 状态：{}）",
                        crate::ui_copy::GITLAB_SAVED_NOTICE,
                        if cfg.has_token {
                            "已配置"
                        } else {
                            "未配置"
                        }
                    ));
                    st.mr.gitlab_config.set(cfg);
                }
                Err(e) => st
                    .settings
                    .gl_status
                    .set(format!("保存失败（仅允许在本机 UDS 配置凭证）: {e}")),
            }
        });
    }

    pub fn test_gitlab_connection(&self) {
        if self.settings.gl_busy.get() {
            return;
        }
        self.settings.gl_busy.set(true);
        self.settings
            .gl_status
            .set("正在测试 GitLab 连接…".to_string());
        self.rpc_silent::<Value, _>("gitlab.testConnection", json!({}), 25, |st, res| {
            st.settings.gl_busy.set(false);
            match res {
                Ok(_) => st
                    .settings
                    .gl_status
                    .set("GitLab 连接测试成功（认证与地址均可用）".to_string()),
                Err(e) => st.settings.gl_status.set(format!("连接失败: {e}")),
            }
        });
    }

    pub fn mint_remote_token(&self) {
        let transport = if self.conn.conn_mode.get() != "wss" {
            self.transport().filter(|t| t.is_connected())
        } else {
            None
        };
        self.mint_remote_token_with_transport(transport);
    }

    pub fn mint_remote_token_with_transport(&self, transport: Option<Arc<dyn RpcTransport>>) {
        if self.settings.mint_busy.get() {
            return;
        }
        let preset = self.settings.mint_preset.get();
        let jwk = self.infra.dpop.public_jwk_value();
        let jkt = self.infra.dpop.thumbprint();
        let payload = build_mint_remote_token_payload(&preset, &jkt, jwk);
        let sock = self.local_socket_path();
        self.settings.mint_busy.set(true);
        self.settings
            .mint_status
            .set("正在通过本机 UDS 签发绑定设备公钥的远程 Token…".to_string());
        let st = self.clone();
        rpc_spawn(async move {
            let res = blocking(move || -> Result<Value, RpcError> {
                if let Some(tr) = transport {
                    return tr.call("auth.createToken", payload, Duration::from_secs(8));
                }
                let one =
                    UdsClient::new_with_lifecycle(sock, Arc::new(|_| {}), Arc::new(|_, _| {}));
                let deadline = std::time::Instant::now() + Duration::from_secs(3);
                while !one.is_connected() && std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(50));
                }
                let r = one.call("auth.createToken", payload, Duration::from_secs(8));
                one.close();
                r
            })
            .await;
            let mapped = match res {
                Ok(Ok(v)) => Ok(Ok(v)),
                Ok(Err(e)) => Ok(Err(e.to_string())),
                Err(e) => Err(e.to_string()),
            };
            let outcome = reduce_mint_remote_token_result(mapped);
            st.settings.mint_busy.set(false);
            if let Some(token) = outcome.token {
                st.settings.minted_token.set(token.clone());
                st.settings.remote_token.set(token);
            }
            st.settings.mint_status.set(outcome.status);
        });
    }
}

impl Store {
    pub fn set_theme_preset(&self, id: &str) {
        if crate::theme::set_active_by_id(id) {
            self.conn.theme_id.set(id.to_string());
            self.conn.theme_epoch.update(|n| *n += 1);
            self.conn.theme_modal_open.set(false);
            self.set_notice(
                format!("主题色已切换为「{}」", crate::theme::current().name),
                "ok",
            );
        }
    }

    pub fn open_theme_modal(&self) {
        self.conn.theme_modal_open.set(true);
    }

    pub fn select_settings_model_driver(&self, driver: String) {
        let key = if driver.trim().is_empty() {
            "omp-rpc".to_string()
        } else {
            driver.trim().to_string()
        };
        let model = self
            .settings
            .default_models
            .get()
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let reasoning = self
            .settings
            .default_reasoning_efforts
            .get()
            .get(&key)
            .cloned()
            .unwrap_or_default();
        self.settings.settings_model_driver.set(key);
        self.settings.settings_default_model.set(model);
        self.settings.settings_default_reasoning.set(reasoning);
        self.settings.settings_model_status.set(String::new());
    }

    pub fn set_settings_default_model(&self, model: String) {
        self.settings.settings_default_model.set(model);
    }

    pub fn set_settings_default_reasoning(&self, effort: String) {
        self.settings.settings_default_reasoning.set(effort);
    }

    pub fn save_model_defaults(&self) {
        let driver = self.settings.settings_model_driver.get();
        let driver = if driver.trim().is_empty() {
            "omp-rpc".to_string()
        } else {
            driver.trim().to_string()
        };
        let model = self.settings.settings_default_model.get();
        let reasoning = self.settings.settings_default_reasoning.get();

        let mut cfg = DesktopConfig::load_from_dir(&self.infra.config_dir);
        cfg.default_models = self.settings.default_models.get();
        cfg.default_reasoning_efforts = self.settings.default_reasoning_efforts.get();
        cfg.set_driver_defaults(&driver, &model, &reasoning);
        self.settings.default_models.set(cfg.default_models.clone());
        self.settings
            .default_reasoning_efforts
            .set(cfg.default_reasoning_efforts.clone());
        if self.launch.launch_driver.get() == driver {
            self.apply_driver_defaults_to_composer(&driver);
        }
        match cfg.save_to_dir(&self.infra.config_dir) {
            Ok(()) => {
                let model_disp = if model.trim().is_empty() {
                    "默认"
                } else {
                    model.trim()
                };
                let effort_disp = if reasoning.trim().is_empty() {
                    "默认"
                } else {
                    reasoning.trim()
                };
                let msg =
                    format!("已保存 {driver} 默认配置（模型：{model_disp} · 推理：{effort_disp}）");
                self.settings.settings_model_status.set(msg.clone());
                self.set_notice(msg, "ok");
            }
            Err(e) => {
                let msg = format!("保存默认模型配置失败: {e}");
                self.settings.settings_model_status.set(msg.clone());
                self.set_notice(msg, "bad");
            }
        }
    }

    pub fn load_policy_rules(&self) {
        if self.settings.policy_rule_workspace.get().trim().is_empty() {
            let default_ws = self.mission.ledger.get().task.cwd.clone();
            let fallback_ws = if default_ws.trim().is_empty() {
                self.launch.launch_cwd.get()
            } else {
                default_ws
            };
            if !fallback_ws.trim().is_empty() {
                self.settings.policy_rule_workspace.set(fallback_ws);
            }
        }
        self.rpc_silent::<PolicyRulesResp, _>(
            "policy.listRules",
            json!({}),
            15,
            |st, res| match res {
                Ok(resp) => {
                    st.settings.policy_rules.set(resp.rules);
                }
                Err(e) => {
                    st.settings.policy_rule_status_tone.set("bad".to_string());
                    st.settings
                        .policy_rule_status
                        .set(format!("加载白名单规则失败: {e}"));
                }
            },
        );
    }

    pub fn add_policy_rule(&self) {
        if self.settings.policy_rule_busy.get() {
            return;
        }
        let scope = self.settings.policy_rule_scope.get().trim().to_string();
        let scope = if scope.is_empty() {
            "workspace".to_string()
        } else {
            scope
        };
        let workspace_root = self.settings.policy_rule_workspace.get().trim().to_string();
        let command_prefix = self.settings.policy_rule_command.get().trim().to_string();
        if command_prefix.is_empty() {
            self.settings.policy_rule_status_tone.set("bad".to_string());
            self.settings
                .policy_rule_status
                .set("请输入命令前缀，例如 cargo test 或 pnpm lint".to_string());
            return;
        }
        if scope == "workspace" && workspace_root.is_empty() {
            self.settings.policy_rule_status_tone.set("bad".to_string());
            self.settings
                .policy_rule_status
                .set("工作区规则需要填写工作区目录路径".to_string());
            return;
        }
        self.settings.policy_rule_busy.set(true);
        self.settings
            .policy_rule_status_tone
            .set("muted".to_string());
        self.settings
            .policy_rule_status
            .set("正在保存规则…".to_string());
        let mut payload = json!({
            "scope": scope,
            "commandPrefix": command_prefix,
            "maxRiskClass": "medium",
        });
        if scope == "workspace" {
            payload["workspaceRoot"] = json!(workspace_root);
        }
        self.rpc_silent::<Value, _>("policy.addRule", payload, 15, |st, res| {
            st.settings.policy_rule_busy.set(false);
            match res {
                Ok(_) => {
                    st.settings.policy_rule_command.set(String::new());
                    st.settings.policy_rule_status_tone.set("ok".to_string());
                    st.settings
                        .policy_rule_status
                        .set("已添加命令白名单规则".to_string());
                    st.set_notice("已添加命令白名单规则", "ok");
                    st.load_policy_rules();
                }
                Err(e) => {
                    let msg =
                        crate::ui_copy::policy_add_rule_error_message(&e.reason_code, &e.message);
                    st.settings.policy_rule_status_tone.set("bad".to_string());
                    st.settings.policy_rule_status.set(msg.clone());
                    st.set_notice(msg, "bad");
                }
            }
        });
    }

    pub fn delete_policy_rule(&self, id: &str) {
        let rid = id.trim().to_string();
        if rid.is_empty() || self.settings.policy_rule_busy.get() {
            return;
        }
        self.settings.policy_rule_busy.set(true);
        self.settings
            .policy_rule_status_tone
            .set("muted".to_string());
        self.rpc_silent::<Value, _>("policy.deleteRule", json!({ "id": rid }), 15, |st, res| {
            st.settings.policy_rule_busy.set(false);
            match res {
                Ok(_) => {
                    st.settings.policy_rule_status_tone.set("ok".to_string());
                    st.settings
                        .policy_rule_status
                        .set("已删除白名单规则".to_string());
                    st.set_notice("已删除白名单规则", "ok");
                    st.load_policy_rules();
                }
                Err(e) => {
                    st.settings.policy_rule_status_tone.set("bad".to_string());
                    st.settings
                        .policy_rule_status
                        .set(format!("删除规则失败: {e}"));
                    st.set_notice(format!("删除规则失败: {e}"), "bad");
                }
            }
        });
    }

    pub fn load_mcp_servers(&self) {
        self.rpc_silent::<McpServerListResp, _>("mcp.list", json!({}), 15, |st, res| match res {
            Ok(resp) => {
                st.settings.mcp_servers.set(resp.servers);
            }
            Err(e) => {
                st.settings
                    .mcp_status
                    .set(format!("加载 MCP 服务器失败: {e}"));
            }
        });
    }

    pub fn edit_mcp_server(&self, entry: &McpServerEntry) {
        self.settings.mcp_edit_id.set(entry.id.clone());
        self.settings.mcp_name.set(entry.name.clone());
        self.settings.mcp_transport.set(entry.transport.clone());
        self.settings.mcp_enabled.set(entry.enabled);
        self.settings
            .mcp_workspace
            .set(entry.workspace_root.clone().unwrap_or_default());
        self.settings
            .mcp_command
            .set(entry.command.clone().unwrap_or_default());
        self.settings.mcp_args.set(entry.args.join(" "));
        self.settings
            .mcp_env
            .set(workstation_desktop_core::format_kv_lines(&entry.env, "="));
        self.settings
            .mcp_url
            .set(entry.url.clone().unwrap_or_default());
        self.settings
            .mcp_headers
            .set(workstation_desktop_core::format_kv_lines(
                &entry.headers,
                ": ",
            ));
        self.settings
            .mcp_status
            .set(format!("正在编辑 MCP 服务器「{}」", entry.name));
    }

    pub fn cancel_edit_mcp_server(&self) {
        self.settings.mcp_edit_id.set(String::new());
        self.settings.mcp_name.set(String::new());
        self.settings.mcp_transport.set("stdio".to_string());
        self.settings.mcp_enabled.set(true);
        self.settings.mcp_workspace.set(String::new());
        self.settings.mcp_command.set(String::new());
        self.settings.mcp_args.set(String::new());
        self.settings.mcp_env.set(String::new());
        self.settings.mcp_url.set(String::new());
        self.settings.mcp_headers.set(String::new());
        self.settings.mcp_status.set(String::new());
    }

    pub fn save_mcp_server(&self) {
        if self.settings.mcp_busy.get() {
            return;
        }
        let draft = workstation_desktop_core::McpServerDraft {
            id: self.settings.mcp_edit_id.get(),
            name: self.settings.mcp_name.get(),
            transport: self.settings.mcp_transport.get(),
            enabled: self.settings.mcp_enabled.get(),
            workspace_root: self.settings.mcp_workspace.get(),
            command: self.settings.mcp_command.get(),
            args_line: self.settings.mcp_args.get(),
            env_lines: self.settings.mcp_env.get(),
            url: self.settings.mcp_url.get(),
            headers_lines: self.settings.mcp_headers.get(),
        };
        let validated = match workstation_desktop_core::validate_mcp_server_draft(&draft) {
            Ok(v) => v,
            Err(msg) => {
                self.settings.mcp_status.set(msg);
                return;
            }
        };
        self.settings.mcp_busy.set(true);
        self.settings
            .mcp_status
            .set("正在保存 MCP 服务器…".to_string());
        let payload = json!({
            "id": validated.id,
            "name": validated.name,
            "transport": validated.transport,
            "enabled": validated.enabled,
            "workspaceRoot": validated.workspace_root,
            "command": validated.command,
            "args": validated.args,
            "env": validated.env,
            "url": validated.url,
            "headers": validated.headers,
        });
        self.rpc_silent::<McpServerListResp, _>("mcp.upsert", payload, 15, |st, res| {
            st.settings.mcp_busy.set(false);
            match res {
                Ok(resp) => {
                    st.settings.mcp_servers.set(resp.servers);
                    st.cancel_edit_mcp_server();
                    st.settings
                        .mcp_status
                        .set("已保存 MCP 服务器配置".to_string());
                    st.set_notice("已保存 MCP 服务器配置", "ok");
                }
                Err(e) => {
                    st.settings
                        .mcp_status
                        .set(format!("保存 MCP 服务器失败: {e}"));
                    st.set_notice(format!("保存 MCP 服务器失败: {e}"), "bad");
                }
            }
        });
    }

    pub fn toggle_mcp_server(&self, entry: &McpServerEntry) {
        if self.settings.mcp_busy.get() {
            return;
        }
        self.settings.mcp_busy.set(true);
        let next_enabled = !entry.enabled;
        let payload = json!({
            "id": entry.id,
            "name": entry.name,
            "transport": entry.transport,
            "enabled": next_enabled,
            "workspaceRoot": entry.workspace_root,
            "command": entry.command,
            "args": entry.args,
            "env": entry.env,
            "url": entry.url,
            "headers": entry.headers,
        });
        self.rpc_silent::<McpServerListResp, _>("mcp.upsert", payload, 15, move |st, res| {
            st.settings.mcp_busy.set(false);
            match res {
                Ok(resp) => {
                    st.settings.mcp_servers.set(resp.servers);
                    st.settings.mcp_status.set(if next_enabled {
                        "已启用 MCP 服务器".to_string()
                    } else {
                        "已停用 MCP 服务器".to_string()
                    });
                }
                Err(e) => {
                    st.settings
                        .mcp_status
                        .set(format!("切换 MCP 状态失败: {e}"));
                    st.set_notice(format!("切换 MCP 状态失败: {e}"), "bad");
                }
            }
        });
    }

    pub fn set_mcp_transport(&self, transport: String) {
        self.settings.mcp_transport.set(transport);
    }

    pub fn delete_mcp_server(&self, id: &str) {
        let sid = id.trim().to_string();
        if sid.is_empty() || self.settings.mcp_busy.get() {
            return;
        }
        self.settings.mcp_busy.set(true);
        self.rpc_silent::<Value, _>("mcp.delete", json!({ "id": sid }), 15, |st, res| {
            st.settings.mcp_busy.set(false);
            match res {
                Ok(_) => {
                    st.settings.mcp_status.set("已删除 MCP 服务器".to_string());
                    st.set_notice("已删除 MCP 服务器", "ok");
                    st.load_mcp_servers();
                }
                Err(e) => {
                    st.settings
                        .mcp_status
                        .set(format!("删除 MCP 服务器失败: {e}"));
                    st.set_notice(format!("删除 MCP 服务器失败: {e}"), "bad");
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::Points;
    use nsh_core::element::Size;
    use nsh_engine::{Clock, EngineConfig, Root};
    use nsh_testing::Headless;
    use std::sync::{Mutex, OnceLock};
    use std::time::SystemTime;
    use workstation_desktop_core::REMOTE_TOKEN_TTL_MS;

    struct MockMintTransport {
        calls: Mutex<Vec<(String, Value)>>,
        response: Mutex<Result<Value, RpcError>>,
    }

    impl MockMintTransport {
        fn new(response: Result<Value, RpcError>) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                response: Mutex::new(response),
            }
        }
    }

    impl RpcTransport for MockMintTransport {
        fn call(&self, method: &str, params: Value, _timeout: Duration) -> Result<Value, RpcError> {
            self.calls
                .lock()
                .unwrap()
                .push((method.to_string(), params));
            self.response.lock().unwrap().clone()
        }

        fn is_connected(&self) -> bool {
            true
        }

        fn kind_label(&self) -> String {
            "mock".to_string()
        }

        fn endpoint_label(&self) -> String {
            "mock://local".to_string()
        }

        fn close(&self) {}
    }

    struct MintScenarioConfig {
        preset: String,
        transport: Arc<MockMintTransport>,
    }

    #[derive(Default, Clone)]
    struct MintSnapshot {
        busy: bool,
        minted_token: String,
        remote_token: String,
        status: String,
        jkt: String,
        jwk: Value,
    }

    fn scenario_cfg() -> &'static Mutex<Option<MintScenarioConfig>> {
        static CFG: OnceLock<Mutex<Option<MintScenarioConfig>>> = OnceLock::new();
        CFG.get_or_init(|| Mutex::new(None))
    }

    fn scenario_snap() -> &'static Mutex<MintSnapshot> {
        static SNAP: OnceLock<Mutex<MintSnapshot>> = OnceLock::new();
        SNAP.get_or_init(|| Mutex::new(MintSnapshot::default()))
    }

    #[component]
    fn MockMintRoot() -> impl IntoElement {
        let cfg = scenario_cfg()
            .lock()
            .unwrap()
            .take()
            .expect("scenario config must be set");
        let store = Store::with_transport(cfg.transport);
        store.settings.mint_preset.set(cfg.preset);
        let jkt = store.infra.dpop.thumbprint();
        let jwk = store.infra.dpop.public_jwk_value();
        store.mint_remote_token();

        let st_eff = store.clone();
        effect(move || {
            let mut snap = scenario_snap().lock().unwrap();
            snap.busy = st_eff.settings.mint_busy.get();
            snap.minted_token = st_eff.settings.minted_token.get();
            snap.remote_token = st_eff.settings.remote_token.get();
            snap.status = st_eff.settings.mint_status.get();
            snap.jkt = jkt.clone();
            snap.jwk = jwk.clone();
        });

        view()
    }

    fn run_mint_scenario(
        preset: &str,
        response: Result<Value, RpcError>,
    ) -> (MintSnapshot, Vec<(String, Value)>) {
        let transport = Arc::new(MockMintTransport::new(response));
        *scenario_snap().lock().unwrap() = MintSnapshot {
            busy: true,
            ..Default::default()
        };
        *scenario_cfg().lock().unwrap() = Some(MintScenarioConfig {
            preset: preset.to_string(),
            transport: transport.clone(),
        });

        let mut config = EngineConfig::new(Root::of::<MockMintRoot>());
        config.viewport = Size::new(Points(640.0), Points(480.0));
        config.clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let mut app = Headless::start(config).expect("headless engine should start");
        app.first_render().expect("first render");

        for _ in 0..80 {
            app.run_for(Duration::from_millis(20)).ok();
            app.settle();
            if !scenario_snap().lock().unwrap().busy {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let snap = scenario_snap().lock().unwrap().clone();
        assert!(
            !snap.busy,
            "mint_remote_token did not complete within timeout"
        );
        let calls = transport.calls.lock().unwrap().clone();
        (snap, calls)
    }

    #[test]
    fn mint_remote_token_uses_mock_transport_for_readonly_success_and_operator_error() {
        // 1. Readonly preset success path
        let (ok_snap, ok_calls) =
            run_mint_scenario("readonly", Ok(json!({ "token": "tok_readonly_abc" })));
        assert_eq!(ok_snap.minted_token, "tok_readonly_abc");
        assert_eq!(ok_snap.remote_token, "tok_readonly_abc");
        assert_eq!(
            ok_snap.status,
            "已生成 7 天有效、绑定本机公钥的 Token（已自动填入远程 Token 输入框）"
        );
        assert_eq!(ok_calls.len(), 1);
        assert_eq!(ok_calls[0].0, "auth.createToken");
        let params = &ok_calls[0].1;
        assert_eq!(
            params["principalId"],
            format!("desktop-{}", &ok_snap.jkt[..8.min(ok_snap.jkt.len())])
        );
        assert_eq!(
            params["scopes"],
            json!(["task:read", "gate:read", "evidence:read"])
        );
        assert_eq!(params["ttlMs"], REMOTE_TOKEN_TTL_MS);
        assert_eq!(params["jwk"], ok_snap.jwk);

        // 2. Operator preset RPC error path
        let (err_snap, err_calls) = run_mint_scenario(
            "operator",
            Err(RpcError::new("SERVER_UNAVAILABLE", "local daemon offline")),
        );
        assert!(err_snap.minted_token.is_empty());
        assert!(err_snap.remote_token.is_empty());
        assert_eq!(
            err_snap.status,
            "签发失败（需在本机且 workstation-server 运行中）: local daemon offline"
        );
        assert_eq!(err_calls.len(), 1);
        assert_eq!(err_calls[0].0, "auth.createToken");
        assert_eq!(
            err_calls[0].1["scopes"],
            json!([
                "task:read",
                "gate:read",
                "evidence:read",
                "repo:read",
                "gitlab:read",
                "task:submit",
                "gate:resolve"
            ])
        );
    }
}
