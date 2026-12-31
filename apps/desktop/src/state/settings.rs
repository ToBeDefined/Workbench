use super::*;

impl Store {
    pub fn run_doctor(&self) {
        if self.doctor_busy.get() {
            return;
        }
        self.doctor_busy.set(true);
        self.doctor_error.set(String::new());
        self.refresh_capabilities();
        self.rpc_silent::<DoctorReport, _>("doctor", json!({}), 12, |st, res| {
            st.doctor_busy.set(false);
            match res {
                Ok(report) => {
                    st.doctor_report.set(Some(report));
                }
                Err(e) => {
                    st.doctor_report.set(None);
                    st.doctor_error.set(format!("doctor 诊断失败: {e}"));
                }
            }
        });
        self.rpc_silent::<SystemHealth, _>("system.health", json!({}), 12, |st, res| match res {
            Ok(health) => {
                st.doctor_health.set(Some(health));
            }
            Err(e) => {
                st.doctor_health.set(None);
                if st.doctor_error.get().is_empty() {
                    st.doctor_error.set(format!("system.health 检查失败: {e}"));
                }
            }
        });
    }

    pub fn load_gitlab_settings(&self) {
        self.rpc_silent::<GitLabConfig, _>("gitlab.getConfig", json!({}), 15, |st, res| {
            if let Ok(cfg) = res {
                let status = format!(
                    "当前状态：baseUrl={}，已配置 Token={}（来源 {}）",
                    cfg.base_url, cfg.has_token, cfg.token_source
                );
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
                    st.gl_status.set(format!(
                        "{}（Token 状态：{}）",
                        crate::ui_copy::GITLAB_SAVED_NOTICE,
                        if cfg.has_token {
                            "已配置"
                        } else {
                            "未配置"
                        }
                    ));
                    st.gitlab_config.set(cfg);
                }
                Err(e) => st
                    .gl_status
                    .set(format!("保存失败（仅允许在本机 UDS 配置凭证）: {e}")),
            }
        });
    }

    pub fn test_gitlab_connection(&self) {
        if self.gl_busy.get() {
            return;
        }
        self.gl_busy.set(true);
        self.gl_status.set("正在测试 GitLab 连接…".to_string());
        self.rpc_silent::<Value, _>("gitlab.testConnection", json!({}), 25, |st, res| {
            st.gl_busy.set(false);
            match res {
                Ok(_) => st
                    .gl_status
                    .set("GitLab 连接测试成功（认证与地址均可用）".to_string()),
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
            vec!["task:read", "gate:read", "evidence:read"]
        } else {
            vec![
                "task:read",
                "gate:read",
                "evidence:read",
                "repo:read",
                "gitlab:read",
                "task:submit",
                "gate:resolve",
            ]
        };
        let jwk = self.infra.dpop.public_jwk_value();
        let jkt = self.infra.dpop.thumbprint();
        let sock = self.local_socket_path();
        self.mint_busy.set(true);
        self.mint_status
            .set("正在通过本机 UDS 签发绑定设备公钥的远程 Token…".to_string());
        let st = self.clone();
        rpc_spawn(async move {
            let res = blocking(move || -> Result<Value, RpcError> {
                let one =
                    UdsClient::new(sock, Arc::new(|_| {}), Arc::new(|_, _| {}), Arc::new(|| {}));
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
                    let token = v
                        .get("token")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    st.minted_token.set(token.clone());
                    st.remote_token.set(token);
                    st.mint_status.set(
                        "已生成 7 天有效、绑定本机公钥的 Token（已自动填入远程 Token 输入框）"
                            .to_string(),
                    );
                }
                Ok(Err(e)) => st.mint_status.set(format!(
                    "签发失败（需在本机且 workstation-server 运行中）: {e}"
                )),
                Err(e) => st.mint_status.set(format!("签发异常: {e}")),
            }
        });
    }
}

impl Store {
    pub fn set_theme_preset(&self, id: &str) {
        if crate::theme::set_active_by_id(id) {
            self.theme_id.set(id.to_string());
            self.theme_epoch.update(|n| *n += 1);
            self.theme_modal_open.set(false);
            self.set_notice(
                format!("主题色已切换为「{}」", crate::theme::current().name),
                "ok",
            );
        }
    }

    pub fn open_theme_modal(&self) {
        self.theme_modal_open.set(true);
    }

    pub fn load_policy_rules(&self) {
        if self.policy_rule_workspace.get().trim().is_empty() {
            let default_ws = self.ledger.get().task.cwd;
            let fallback_ws = if default_ws.trim().is_empty() {
                self.launch_cwd.get()
            } else {
                default_ws
            };
            if !fallback_ws.trim().is_empty() {
                self.policy_rule_workspace.set(fallback_ws);
            }
        }
        self.rpc_silent::<PolicyRulesResp, _>(
            "policy.listRules",
            json!({}),
            15,
            |st, res| match res {
                Ok(resp) => {
                    st.policy_rules.set(resp.rules);
                }
                Err(e) => {
                    st.policy_rule_status
                        .set(format!("加载白名单规则失败: {e}"));
                }
            },
        );
    }

    pub fn add_policy_rule(&self) {
        if self.policy_rule_busy.get() {
            return;
        }
        let scope = self.policy_rule_scope.get().trim().to_string();
        let scope = if scope.is_empty() {
            "workspace".to_string()
        } else {
            scope
        };
        let workspace_root = self.policy_rule_workspace.get().trim().to_string();
        let command_prefix = self.policy_rule_command.get().trim().to_string();
        if command_prefix.is_empty() {
            self.policy_rule_status
                .set("请输入命令前缀，例如 cargo test 或 pnpm lint".to_string());
            return;
        }
        if scope == "workspace" && workspace_root.is_empty() {
            self.policy_rule_status
                .set("工作区规则需要填写工作区目录路径".to_string());
            return;
        }
        self.policy_rule_busy.set(true);
        self.policy_rule_status.set("正在保存规则…".to_string());
        let mut payload = json!({
            "scope": scope,
            "commandPrefix": command_prefix,
            "maxRiskClass": "medium",
        });
        if scope == "workspace" {
            payload["workspaceRoot"] = json!(workspace_root);
        }
        self.rpc_silent::<Value, _>("policy.addRule", payload, 15, |st, res| {
            st.policy_rule_busy.set(false);
            match res {
                Ok(_) => {
                    st.policy_rule_command.set(String::new());
                    st.policy_rule_status
                        .set("已添加命令白名单规则".to_string());
                    st.set_notice("已添加命令白名单规则", "ok");
                    st.load_policy_rules();
                }
                Err(e) => {
                    st.policy_rule_status.set(format!("添加规则失败: {e}"));
                    st.set_notice(format!("添加规则失败: {e}"), "bad");
                }
            }
        });
    }

    pub fn delete_policy_rule(&self, id: &str) {
        let rid = id.trim().to_string();
        if rid.is_empty() || self.policy_rule_busy.get() {
            return;
        }
        self.policy_rule_busy.set(true);
        self.rpc_silent::<Value, _>("policy.deleteRule", json!({ "id": rid }), 15, |st, res| {
            st.policy_rule_busy.set(false);
            match res {
                Ok(_) => {
                    st.policy_rule_status.set("已删除白名单规则".to_string());
                    st.set_notice("已删除白名单规则", "ok");
                    st.load_policy_rules();
                }
                Err(e) => {
                    st.policy_rule_status.set(format!("删除规则失败: {e}"));
                    st.set_notice(format!("删除规则失败: {e}"), "bad");
                }
            }
        });
    }
}
