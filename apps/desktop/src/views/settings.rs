use crate::state::Store;
use crate::theme as t;
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_core::prelude::*;

pub fn settings_view(st: Store) -> View {
    let sections: [(&str, &str); 7] = [
        ("appearance", "外观与快捷键"),
        ("models", "模型与推理"),
        ("connection", "服务连接"),
        ("mcp", "MCP 工具服务"),
        ("allowlist", "命令白名单"),
        ("gitlab", "GitLab 集成"),
        ("diagnostics", "高级与诊断"),
    ];

    let mut nav_items: Vec<AnyElement> = Vec::new();
    for (id, label) in sections {
        let st_bg = st.clone();
        let st_tx = st.clone();
        let st_sel = st.clone();
        let st_press = st.clone();
        let id_bg = id.to_string();
        let id_tx = id.to_string();
        let id_sel = id.to_string();
        let id_press = id.to_string();
        nav_items.push(
            k::interactive_row(&format!("settings-nav-{id}"), move || {
                st_press.select_settings_section(&id_press);
            })
            .w_full()
            .px(px(11.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .selected(move || st_sel.settings.settings_section.get() == id_sel)
            .bg(move || {
                if st_bg.settings.settings_section.get() == id_bg {
                    t::accent_tint(0.12)
                } else {
                    t::hover_tint(0.0)
                }
            })
            .hover(|s| s.bg(t::hover_tint(0.05)))
            .child(
                text(label)
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || {
                        if st_tx.settings.settings_section.get() == id_tx {
                            t::accent_soft()
                        } else {
                            t::text_sec()
                        }
                    }),
            )
            .into_element(),
        );
    }

    let left_rail = card()
        .test_id("settings-nav-rail")
        .w(px(204.0))
        .min_w(px(204.0))
        .p(px(10.0))
        .flex_col()
        .gap(px(4.0))
        .child(
            view()
                .px(px(10.0))
                .pt(px(4.0))
                .pb(px(8.0))
                .child(k::heading("连接与设置", 15.0)),
        )
        .children(nav_items);

    let st_app_c = st.clone();
    let st_app = st.clone();
    let st_models_c = st.clone();
    let st_models = st.clone();
    let st_conn_c = st.clone();
    let st_conn = st.clone();
    let st_mcp_c = st.clone();
    let st_mcp = st.clone();
    let st_allow_c = st.clone();
    let st_allow = st.clone();
    let st_gl_c = st.clone();
    let st_gl = st.clone();
    let st_diag_c = st.clone();
    let st_diag = st;

    let right_pane = scroll().flex_1().h_full().child(
        view()
            .flex_col()
            .gap(px(12.0))
            .pb(px(20.0))
            .child(when(
                move || st_app_c.settings.settings_section.get() == "appearance",
                move || appearance_card(st_app.clone()).into_element(),
            ))
            .child(when(
                move || st_models_c.settings.settings_section.get() == "models",
                move || model_defaults_card(st_models.clone()).into_element(),
            ))
            .child(when(
                move || st_conn_c.settings.settings_section.get() == "connection",
                move || {
                    view()
                        .flex_col()
                        .gap(px(12.0))
                        .child(connection_card(st_conn.clone()))
                        .child(dpop_card(st_conn.clone()))
                        .into_element()
                },
            ))
            .child(when(
                move || st_mcp_c.settings.settings_section.get() == "mcp",
                move || mcp_servers_card(st_mcp.clone()).into_element(),
            ))
            .child(when(
                move || st_allow_c.settings.settings_section.get() == "allowlist",
                move || allowlist_rules_card(st_allow.clone()).into_element(),
            ))
            .child(when(
                move || st_gl_c.settings.settings_section.get() == "gitlab",
                move || gitlab_card(st_gl.clone()).into_element(),
            ))
            .child(when(
                move || st_diag_c.settings.settings_section.get() == "diagnostics",
                move || developer_diagnostics_card(st_diag.clone()).into_element(),
            )),
    );

    view()
        .flex_1()
        .h_full()
        .w_full()
        .flex_row()
        .items_start()
        .gap(px(14.0))
        .child(left_rail)
        .child(right_pane)
}

fn model_defaults_card(st: Store) -> View {
    let st_drv = st.clone();
    let st_presets = st.clone();
    let st_model_set = st.clone();
    let st_reason_set = st.clone();
    let st_save = st.clone();
    let st_status = st.clone();

    card()
        .p(px(16.0))
        .flex_col()
        .gap(px(11.0))
        .test_id("card-model-defaults")
        .child(k::heading("默认模型与推理强度", 14.0))
        .child(k::text_label(
            "按驱动配置新建任务时的默认模型与推理强度（仅保存非敏感偏好，留空则沿用驱动原生模型角色配置）。",
            11.5,
            t::text_muted(),
        ))
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(k::text_label("目标驱动", 11.5, t::text_sec()))
                .child(k::select_pills(
                    &[
                        ("omp-rpc", "OMP RPC"),
                        ("codex-acp", "Codex ACP"),
                        ("claude-code-acp", "Claude Code ACP"),
                        ("acp-v1", "ACP v1"),
                    ],
                    st.settings.settings_model_driver,
                    move |v| st_drv.select_settings_model_driver(v),
                    "settings-model-driver-",
                )),
        )
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(k::text_label("模型预设", 11.5, t::text_sec()))
                .child(k::select_pills_dynamic(
                    move || {
                        let drv = st_presets.settings.settings_model_driver.get();
                        workstation_desktop_core::model_presets_for_driver(&drv)
                    },
                    st.settings.settings_default_model,
                    move |v| st_model_set.set_settings_default_model(v),
                    "settings-default-model-",
                )),
        )
        .child(k::labeled_text_field(
            "默认模型 ID（留空使用驱动默认）",
            st.settings.settings_default_model,
            "例如 anthropic/claude-sonnet-4-5 或 gpt-5.3-codex",
            "input-settings-default-model",
            false,
            34.0,
        ))
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(k::text_label("默认推理强度", 11.5, t::text_sec()))
                .child(k::select_pills(
                    &[
                        ("", "默认"),
                        ("low", "Low"),
                        ("medium", "Medium"),
                        ("high", "High"),
                    ],
                    st.settings.settings_default_reasoning,
                    move |v| st_reason_set.set_settings_default_reasoning(v),
                    "settings-default-reasoning-",
                )),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(k::btn(
                    "保存默认配置",
                    k::BtnKind::Primary,
                    "btn-save-model-defaults",
                    move || st_save.save_model_defaults(),
                ))
                .child(k::text_label_dyn(
                    move || k::sh(st_status.settings.settings_model_status.get()),
                    11.3,
                    t::text_sec(),
                )),
        )
}

fn connection_card(st: Store) -> View {
    let st_local = st.clone();
    let st_remote = st.clone();
    let st_remote2 = st.clone();
    let st_cb = st.clone();
    let st_cur = st.clone();
    let st_sc = st.clone();
    let st_insec_bg = st.clone();
    let st_insec_lbl = st.clone();
    let st_insec_set = st.clone();
    let st_insec_warn = st.clone();
    let st_err_cond = st.clone();
    let st_err_body = st.clone();
    let st_doc = st.clone();

    card()
        .p(px(16.0))
        .flex_col()
        .gap(px(11.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(k::heading("服务连接与权限", 14.0))
                .child({
                    let st_cb_lbl = st_cb.clone();
                    k::status_badge_dynamic(
                        move || match st_cb.effective_connection_state() {
                            workstation_desktop_core::ConnectionState::Connected => "ok",
                            workstation_desktop_core::ConnectionState::Connecting => "warn",
                            workstation_desktop_core::ConnectionState::Disconnected => "bad",
                        },
                        move || match st_cb_lbl.effective_connection_state() {
                            workstation_desktop_core::ConnectionState::Connected => {
                                "已连接".to_string()
                            }
                            workstation_desktop_core::ConnectionState::Connecting => {
                                "连接中…".to_string()
                            }
                            workstation_desktop_core::ConnectionState::Disconnected => {
                                "未连接".to_string()
                            }
                        },
                    )
                }),
        )
        .child(k::kv_row("当前通道", move || {
            let mode = st_cur.conn.conn_mode.get();
            if st_cur.settings.dev_diagnostics.get() {
                k::sh(format!(
                    "{} · {}",
                    mode.to_uppercase(),
                    st_cur.conn.conn_endpoint.get()
                ))
            } else if mode == "wss" {
                k::sh("远程安全连接")
            } else {
                k::sh("本地服务连接")
            }
        }))
        .child(k::kv_row("有效权限", move || {
            k::sh(st_sc.conn.active_scopes.get())
        }))
        .child(when(
            move || !st_err_cond.conn.last_conn_error.get().is_empty(),
            move || {
                let st_et = st_err_body.clone();
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(t::bad().opacity(0.11))
                    .border(px(1.0))
                    .border_color(t::bad().opacity(0.35))
                    .test_id("settings-conn-error")
                    .child(
                        text(move || {
                            k::sh(format!(
                                "最近连接错误：{}",
                                st_et.conn.last_conn_error.get()
                            ))
                        })
                        .text_size(px(11.5))
                        .text_color(t::bad())
                        .select_text(),
                    )
                    .into_element()
            },
        ))
        .child(k::divider())
        .child(k::text_label(
            "本地服务连接（仅本机可用，零网络暴露）",
            12.0,
            t::text_sec(),
        ))
        .child(
            view()
                .flex_row()
                .items_end()
                .gap(px(8.0))
                .child(
                    k::labeled_text_field(
                        "本地服务路径",
                        st.settings.local_socket_input,
                        "~/.workstation/workstation.sock",
                        "input-local-socket",
                        false,
                        34.0,
                    )
                    .flex_1(),
                )
                .child(k::btn(
                    "切换到本地服务",
                    k::BtnKind::Primary,
                    "btn-connect-local",
                    move || {
                        let sock = st_local.settings.local_socket_input.get();
                        st_local.connect_local(&sock);
                    },
                )),
        )
        .child(k::divider())
        .child(k::text_label(
            "远程安全连接（加密通道 + 设备绑定访问令牌）",
            12.0,
            t::text_sec(),
        ))
        .child(k::labeled_text_field(
            "远程服务地址",
            st.settings.remote_url,
            "wss://your-host.example.com/ws（仅填域名自动补 /ws）",
            "input-remote-url",
            false,
            34.0,
        ))
        .child(k::labeled_text_field_with(
            "远程访问令牌",
            st.settings.remote_token,
            "输入访问令牌或点击下方一键签发",
            "input-remote-token",
            false,
            34.0,
            |i| i.masked(true),
        ))
        .child(
            view()
                .flex_row()
                .items_end()
                .gap(px(8.0))
                .child(
                    k::labeled_text_field(
                        "自定义根证书路径（可选）",
                        st.settings.remote_ca_path,
                        "/path/to/ca.pem（留空使用系统根证书）",
                        "input-remote-ca",
                        false,
                        34.0,
                    )
                    .flex_1(),
                )
                .child(k::toggle_btn(
                    move || {
                        if st_insec_lbl.settings.remote_insecure.get() {
                            "已开启跳过证书校验（危险）".to_string()
                        } else {
                            "跳过证书校验（仅自签开发）".to_string()
                        }
                    },
                    move || st_insec_bg.settings.remote_insecure.get(),
                    "btn-remote-insecure",
                    move || {
                        let cur = st_insec_set.settings.remote_insecure.get();
                        st_insec_set.settings.remote_insecure.set(!cur);
                    },
                )),
        )
        .child(when(
            move || st_insec_warn.settings.remote_insecure.get(),
            || {
                k::text_label(
                    "警告：跳过证书校验仅用于临时自签联调，生产远程请配置根证书路径。",
                    11.0,
                    t::warn(),
                )
                .into_element()
            },
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(k::btn(
                    "连接远程服务",
                    k::BtnKind::Primary,
                    "btn-connect-remote",
                    move || {
                        st_remote.connect_remote();
                    },
                ))
                .child(k::btn_small(
                    "断开回本地",
                    k::BtnKind::Secondary,
                    "btn-remote-back-local",
                    move || {
                        let p = st_remote2.local_socket_path();
                        st_remote2.connect_local(&p);
                    },
                )),
        )
        .child(k::divider())
        .child(doctor_section(st_doc))
}

fn doctor_section(st: Store) -> View {
    let st_run = st.clone();
    let st_busy = st.clone();
    let st_err_c = st.clone();
    let st_err_b = st.clone();
    let st_health_c = st.clone();
    let st_health_b = st.clone();
    let st_cap_summary = st.clone();
    let st_cap_refresh = st.clone();
    let st_rep_c = st.clone();
    let st_rep_items = st.clone();

    view()
        .w_full()
        .flex_col()
        .gap(px(9.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(k::text_label("连接与服务诊断", 12.0, t::text_sec()))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(when(
                            move || st_busy.settings.doctor_busy.get(),
                            || {
                                k::text_label("正在执行诊断…", 11.0, t::accent_soft())
                                    .into_element()
                            },
                        ))
                        .child(k::btn_small(
                            "刷新能力清单",
                            k::BtnKind::Ghost,
                            "btn-refresh-capabilities",
                            move || {
                                st_cap_refresh.refresh_capabilities();
                            },
                        ))
                        .child(k::btn_small_loading(
                            "运行诊断",
                            "诊断中…",
                            st.settings.doctor_busy,
                            k::BtnKind::Secondary,
                            "btn-run-doctor",
                            move || {
                                st_run.run_doctor();
                            },
                        )),
                ),
        )
        .child(
            k::well()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .test_id("capability-discovery-status")
                .child(
                    text(move || k::sh(st_cap_summary.conn.capabilities.get().summary_line()))
                        .text_size(px(11.2))
                        .font_family("SF Mono, Menlo, monospace")
                        .text_color(t::text_sec()),
                ),
        )
        .child(when(
            move || !st_err_c.settings.doctor_error.get().is_empty(),
            move || {
                let s = st_err_b.clone();
                text(move || k::sh(s.settings.doctor_error.get()))
                    .text_size(px(11.3))
                    .text_color(t::bad())
                    .test_id("doctor-error")
                    .into_element()
            },
        ))
        .child(when(
            move || st_health_c.settings.doctor_health.get().is_some(),
            move || {
                let s = st_health_b.clone();
                k::well()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .test_id("doctor-health")
                    .child(
                        text(move || {
                            if let Some(h) = s.settings.doctor_health.get() {
                                k::sh(format!(
                                    "Server 健康：{} v{} · PID {} · 客户端 {} · {}",
                                    h.engine, h.version, h.pid, h.connected_clients, h.socket_path
                                ))
                            } else {
                                k::sh(String::new())
                            }
                        })
                        .text_size(px(11.2))
                        .font_family("SF Mono, Menlo, monospace")
                        .text_color(t::text_sec()),
                    )
                    .into_element()
            },
        ))
        .child(when(
            move || st_rep_c.settings.doctor_report.get().is_some(),
            move || {
                let s_items = st_rep_items.clone();
                view()
                    .w_full()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(8.0))
                    .test_id("doctor-checks")
                    .child(each(
                        move || {
                            s_items
                                .settings
                                .doctor_report
                                .get()
                                .map(|r| r.checks)
                                .unwrap_or_default()
                        },
                        |c: &crate::types::DoctorCheck| c.name.clone(),
                        move |item: ReadSignal<crate::types::DoctorCheck>, _| -> AnyElement {
                            let c = item.get();
                            let tid = format!("doctor-check-{}", c.name);
                            let badge = if c.ok { "PASS" } else { "FAIL" };
                            let tone = if c.ok { "ok" } else { "bad" };
                            let detail = if c.path.is_empty() {
                                format!("{} · {}", c.name, badge)
                            } else {
                                format!("{} · {} ({})", c.name, badge, c.path)
                            };
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(9.0))
                                .py(px(5.0))
                                .rounded(px(8.0))
                                .bg(t::tone_bg(tone))
                                .border(px(1.0))
                                .border_color(t::tone_color(tone).opacity(0.35))
                                .test_id(&tid)
                                .child(view().size(px(6.5)).rounded_full().bg(t::tone_color(tone)))
                                .child(
                                    text(detail)
                                        .text_size(px(11.2))
                                        .font_family("SF Mono, Menlo, monospace")
                                        .text_color(t::tone_color(tone)),
                                )
                                .into_element()
                        },
                    ))
                    .into_element()
            },
        ))
}

fn dpop_card(st: Store) -> View {
    let st_mint = st.clone();
    let st_copy_jwk = st.clone();
    let st_jkt = st.clone();
    let st_mstat = st.clone();
    let st_tok_cond = st.clone();
    let st_tok_body = st.clone();
    let st_adv_lbl = st.clone();
    let st_adv_bg = st.clone();
    let st_adv_tog = st.clone();
    let st_adv_cond = st.clone();

    card()
        .p(px(16.0))
        .flex_col()
        .gap(px(10.0))
        .child(k::heading("远程访问令牌签发", 14.0))
        .child(k::text_label(
            "为远程连接签发与本机设备绑定的访问令牌，仅需在本机连接下操作。",
            11.3,
            t::text_muted(),
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(k::select_pills(
                    &[
                        ("operator", "操作员（读+任务+审批）"),
                        ("readonly", "只读观察"),
                    ],
                    st.settings.mint_preset,
                    move |v| st_mint.settings.mint_preset.set(v),
                    "mint-preset-",
                ))
                .child(k::btn_loading(
                    "一键签发 7 天远程令牌",
                    "签发中…",
                    st.settings.mint_busy,
                    k::BtnKind::Primary,
                    "btn-mint-token",
                    {
                        let s = st.clone();
                        move || s.mint_remote_token()
                    },
                )),
        )
        .child(k::text_label_dyn(
            move || k::sh(st_mstat.settings.mint_status.get()),
            11.3,
            t::text_sec(),
        ))
        .child(when(
            move || !st_tok_cond.settings.minted_token.get().is_empty(),
            move || {
                let st_c = st_tok_body.clone();
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(k::mono_label(
                        "访问令牌已生成并填入上方输入框（点击复制）",
                        11.0,
                        t::ok(),
                    ))
                    .child(k::btn_small(
                        "复制令牌",
                        k::BtnKind::Secondary,
                        "btn-copy-minted-token",
                        move || {
                            let tok = st_c.settings.minted_token.get();
                            spawn(async move {
                                let _ = set_clipboard_text(tok).await;
                            });
                            st_c.set_notice("远程访问令牌已复制（请妥善保存）", "ok");
                        },
                    ))
                    .into_element()
            },
        ))
        .child(k::divider())
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(k::text_label("高级协议与设备密钥详情", 12.0, t::text_sec()))
                .child(k::toggle_btn(
                    move || {
                        if st_adv_lbl.settings.settings_advanced_protocol_open.get() {
                            "收起协议详情 ▴".to_string()
                        } else {
                            "展开协议详情 ▾".to_string()
                        }
                    },
                    move || st_adv_bg.settings.settings_advanced_protocol_open.get(),
                    "btn-toggle-protocol-details",
                    move || {
                        st_adv_tog.toggle_settings_advanced_protocol();
                    },
                )),
        )
        .child(when(
            move || st_adv_cond.settings.settings_advanced_protocol_open.get(),
            move || {
                let st_jkt_inner = st_jkt.clone();
                let st_copy_inner = st_copy_jwk.clone();
                k::well()
                    .test_id("settings-protocol-details")
                    .w_full()
                    .p(px(10.0))
                    .flex_col()
                    .gap(px(8.0))
                    .child(k::text_label(
                        crate::ui_copy::DPOP_DESCRIPTION,
                        11.2,
                        t::text_muted(),
                    ))
                    .child(k::kv_row("公钥指纹 JKT", move || {
                        k::sh(st_jkt_inner.settings.dpop_jkt.get())
                    }))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(k::text_label("设备公钥 JWK", 12.0, t::text_muted()))
                            .child(k::btn_small(
                                "复制公钥 JWK",
                                k::BtnKind::Ghost,
                                "btn-copy-jwk",
                                move || {
                                    let jwk = st_copy_inner.settings.dpop_jwk.get();
                                    spawn(async move {
                                        let _ = set_clipboard_text(jwk).await;
                                    });
                                    st_copy_inner.set_notice("设备公钥 JWK 已复制到剪贴板", "ok");
                                },
                            )),
                    )
                    .child(k::mono_label(
                        "底层协议：Unix Domain Socket (UDS) · WSS + TLS + DPoP · RPC: doctor / system.health / system.capabilities",
                        10.6,
                        t::text_muted(),
                    ))
                    .into_element()
            },
        ))
}

fn gitlab_card(st: Store) -> View {
    let st_save = st.clone();
    let st_test = st.clone();
    let st_glstat = st.clone();
    card()
        .p(px(16.0))
        .flex_col()
        .gap(px(10.0))
        .child(k::heading("GitLab 集成配置", 14.0))
        .child(k::text_label(
            crate::ui_copy::GITLAB_DESCRIPTION,
            11.2,
            t::text_muted(),
        ))
        .child(k::labeled_text_field(
            "GitLab 服务地址",
            st.settings.gl_base_url,
            "https://gitlab.example.com",
            "input-gl-base",
            false,
            34.0,
        ))
        .child(k::labeled_text_field_with(
            "GitLab 个人访问令牌",
            st.settings.gl_token,
            "glpat-…（输入后点保存，不回显）",
            "input-gl-token",
            false,
            34.0,
            |i| i.masked(true),
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(k::btn_loading(
                    "保存 GitLab 配置",
                    "保存中…",
                    st.settings.gl_busy,
                    k::BtnKind::Primary,
                    "btn-save-gitlab",
                    move || st_save.save_gitlab_settings(),
                ))
                .child(k::btn_loading(
                    "测试连接",
                    "测试中…",
                    st.settings.gl_busy,
                    k::BtnKind::Secondary,
                    "btn-test-gitlab",
                    move || st_test.test_gitlab_connection(),
                )),
        )
        .child(k::text_label_dyn(
            move || k::sh(st_glstat.settings.gl_status.get()),
            11.3,
            t::text_sec(),
        ))
}

fn appearance_card(st: Store) -> View {
    let st_cur_t = st.clone();
    card()
        .p(px(16.0))
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(k::heading("外观主题", 14.0))
                .child(
                    text(move || {
                        let tid = st_cur_t.conn.theme_id.get();
                        let name = t::palette_by_id(&tid).map(|p| p.name).unwrap_or("冰川青蓝");
                        k::sh(format!("当前主题：{name}"))
                    })
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t::accent_soft()),
                ),
        )
        .child(k::text_label(
            crate::ui_copy::APPEARANCE_DESCRIPTION,
            11.5,
            t::text_sec(),
        ))
        .child(crate::views::theme_picker::theme_picker_list(
            st.clone(),
            false,
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .pt(px(4.0))
                .border_t(px(1.0))
                .border_color(t::hairline())
                .child(k::text_label(
                    "键盘快捷键：支持命令面板、任务子标签 1–5、侧栏搜索与快捷速查表",
                    11.5,
                    t::text_sec(),
                ))
                .child(k::btn_small(
                    "查看快捷键速查表 (?)",
                    k::BtnKind::Secondary,
                    "btn-open-shortcuts",
                    move || st.open_shortcuts_modal(),
                )),
        )
}

fn developer_diagnostics_card(st: Store) -> View {
    let st_lbl = st.clone();
    let st_bg = st.clone();
    let st_set = st.clone();
    let st_cond = st.clone();
    let st_body = st.clone();

    card()
        .p(px(16.0))
        .flex_col()
        .gap(px(10.0))
        .test_id("card-dev-diagnostics")
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(k::heading("开发者诊断 (Developer Diagnostics)", 14.0))
                .child(k::toggle_btn(
                    move || {
                        if st_lbl.settings.dev_diagnostics.get() {
                            "已开启开发者诊断".to_string()
                        } else {
                            "开启开发者诊断".to_string()
                        }
                    },
                    move || st_bg.settings.dev_diagnostics.get(),
                    "btn-toggle-dev-diagnostics",
                    move || {
                        let next = !st_set.settings.dev_diagnostics.get();
                        st_set.set_dev_diagnostics(next);
                    },
                )),
        )
        .child(k::text_label(
            crate::ui_copy::DEV_DIAGNOSTICS_DESCRIPTION,
            11.3,
            t::text_muted(),
        ))
        .child(when(
            move || st_cond.settings.dev_diagnostics.get(),
            move || {
                let st_ep = st_body.clone();
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(8.0))
                    .test_id("dev-diagnostics-panel")
                    .child(k::divider())
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(k::btn_small(
                                "开启 FPS 性能面板",
                                k::BtnKind::Secondary,
                                "btn-fps-on",
                                || {
                                    set_fps_enabled(true);
                                },
                            ))
                            .child(k::btn_small(
                                "关闭 FPS 面板",
                                k::BtnKind::Ghost,
                                "btn-fps-off",
                                || {
                                    set_fps_enabled(false);
                                },
                            )),
                    )
                    .child(k::kv_row("本地 UDS 路径", move || {
                        k::sh(st_ep.local_socket_path())
                    }))
                    .child(k::mono_label(
                        crate::ui_copy::ENGINE_BUILD_DETAILS,
                        11.0,
                        t::text_muted(),
                    ))
                    .into_element()
            },
        ))
}

pub fn step_up_modal(st: Store) -> AnyElement {
    let st_open = st.settings.step_up_open;
    let st_dismiss = st.clone();
    let st_close = st.clone();
    let st_close2 = st.clone();
    let st_submit = st.clone();
    let st_code = st.clone();
    let st_err = st.clone();
    k::modal_card(
        st_open,
        "modal-step-up",
        440.0,
        420.0,
        move || st_dismiss.settings.step_up_open.set(false),
        move || {
            let st_c1 = st_close.clone();
            let st_c2 = st_close2.clone();
            let st_s = st_submit.clone();
            let st_cd = st_code.clone();
            let st_e = st_err.clone();
            view()
                .flex_col()
                .child(k::modal_header(
                    "安全二次提权 (TOTP)",
                    "高危门禁需要 6 位动态验证码换取 5 分钟提权凭证",
                    move || {
                        st_c1.settings.step_up_open.set(false);
                    },
                    "btn-close-step-up",
                ))
                .child(
                    view()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .child(k::labeled_text_field_with(
                            "6 位 TOTP 验证码",
                            st_cd.settings.step_up_code,
                            "例如 123456",
                            "input-step-up-code",
                            false,
                            40.0,
                            |i| i.auto_focus(true),
                        ))
                        .child(
                            k::live_text_alert(
                                move || k::sh(st_e.settings.step_up_error.get()),
                                11.5,
                                t::bad(),
                            )
                            .test_id("step-up-error"),
                        )
                        .child(
                            view()
                                .flex_row()
                                .justify_end()
                                .gap(px(8.0))
                                .child(k::btn_small(
                                    "取消",
                                    k::BtnKind::Secondary,
                                    "btn-cancel-step-up",
                                    move || {
                                        st_c2.settings.step_up_open.set(false);
                                    },
                                ))
                                .child(k::btn(
                                    "提权并继续审批",
                                    k::BtnKind::Primary,
                                    "btn-submit-step-up",
                                    move || {
                                        st_s.submit_step_up();
                                    },
                                )),
                        ),
                )
                .into_element()
        },
    )
}

fn allowlist_rules_card(st: Store) -> View {
    let st_ref = st.clone();
    let st_scope = st.clone();
    let st_scope_ws = st.clone();
    let st_ws_field = st.clone();
    let st_add = st.clone();
    let st_stat = st.clone();
    let st_empty = st.clone();
    let st_list = st.clone();
    let st_del = st.clone();

    card()
        .p(px(16.0))
        .flex_col()
        .gap(px(10.0))
        .test_id("policy-rules-card")
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(k::heading("命令自动放行白名单", 14.0))
                .child(k::btn_small(
                    "刷新规则",
                    k::BtnKind::Ghost,
                    "btn-refresh-policy-rules",
                    move || st_ref.load_policy_rules(),
                )),
        )
        .child(k::text_label(
            "仅对低/中风险命令生效，高危与极危命令永不自动放行；管道或链式命令中每一段都必须命中白名单。",
            11.3,
            t::text_muted(),
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(k::field_label("规则范围").flex_none())
                .child(k::select_pills_labeled(
                    "规则范围",
                    &[("workspace", "工作区范围"), ("global", "全局范围")],
                    st.settings.policy_rule_scope,
                    move |v| st_scope.settings.policy_rule_scope.set(v),
                    "policy-scope-",
                )),
        )
        .child(when(
            move || st_scope_ws.settings.policy_rule_scope.get() != "global",
            move || {
                k::labeled_text_field(
                    "工作区根目录",
                    st_ws_field.settings.policy_rule_workspace,
                    "/path/to/workspace",
                    "input-policy-workspace",
                    false,
                    34.0,
                )
                .into_element()
            },
        ))
        .child(
            view()
                .flex_row()
                .items_end()
                .gap(px(8.0))
                .child(
                    k::labeled_text_field(
                        "允许的命令前缀",
                        st.settings.policy_rule_command,
                        "例如 cargo test 或 pnpm lint",
                        "input-policy-command",
                        false,
                        34.0,
                    )
                    .flex_1(),
                )
                .child(k::btn_loading(
                    "添加规则",
                    "添加中…",
                    st.settings.policy_rule_busy,
                    k::BtnKind::Primary,
                    "btn-add-policy-rule",
                    move || st_add.add_policy_rule(),
                )),
        )
        .child({
            let st_t = st_stat.clone();
            let st_col = st_stat.clone();
            k::live_text_status(
                move || k::sh(st_t.settings.policy_rule_status.get()),
                11.3,
                t::text_sec(),
            )
            .test_id("policy-rule-status")
            .font_weight(FontWeight::MEDIUM)
            .text_color(
                move || match st_col.settings.policy_rule_status_tone.get().as_str() {
                    "bad" => t::bad(),
                    "ok" => t::ok(),
                    _ => t::text_sec(),
                },
            )
        })
        .child(k::divider())
        .child(when(
            move || st_empty.settings.policy_rules.get().is_empty(),
            || {
                k::text_label("暂无持久化白名单规则。", 11.5, t::text_muted()).into_element()
            },
        ))
        .child(
            view()
                .flex_col()
                .gap(px(6.0))
                .test_id("policy-rules-list")
                .child(each(
                    move || st_list.settings.policy_rules.get(),
                    |r: &crate::types::PolicyRuleRecord| r.id.clone(),
                    move |item: ReadSignal<crate::types::PolicyRuleRecord>, _| -> AnyElement {
                        let r = item.get();
                        let rid = r.id.clone();
                        let st_d = st_del.clone();
                        let scope_badge = if r.scope == "global" {
                            "全局".to_string()
                        } else {
                            "工作区".to_string()
                        };
                        let cmd_prefix = r.command_prefix_display();
                        let ws_label = r.workspace_root.clone();
                        let risk_label = crate::ui_copy::risk_class_label(&r.max_risk_class);
                        let is_legacy_broad = r.prefix_tokens.is_empty();
                        let del_tid = format!("btn-delete-policy-rule-{}", r.id);
                        let row_tid = format!("policy-rule-row-{}", r.id);
                        let legacy_tid = format!("policy-rule-legacy-note-{}", r.id);
                        let busy_sig = st_d.settings.policy_rule_busy;

                        let mut detail_col = view()
                            .flex_col()
                            .gap(px(3.0))
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        view()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(4.0))
                                            .bg(t::accent().opacity(0.14))
                                            .child(
                                                text(scope_badge)
                                                    .text_size(px(10.5))
                                                    .text_color(t::accent()),
                                            ),
                                    )
                                    .child(
                                        text(cmd_prefix)
                                            .text_size(px(12.2))
                                            .font_family("SF Mono, Menlo, monospace")
                                            .text_color(t::text()),
                                    ),
                            )
                            .child(if ws_label.is_empty() {
                                k::text_label(
                                    format!("最高放行风险：{risk_label}"),
                                    10.8,
                                    t::text_muted(),
                                )
                            } else {
                                k::text_label(
                                    format!("{ws_label} · 最高放行风险：{risk_label}"),
                                    10.8,
                                    t::text_muted(),
                                )
                            });
                        if is_legacy_broad {
                            detail_col = detail_col.child(
                                text("旧版宽泛规则（匹配该程序全部子命令），建议删除后重建为精确前缀")
                                    .test_id(&legacy_tid)
                                    .text_size(px(10.6))
                                    .text_color(t::warn()),
                            );
                        }

                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(8.0))
                            .bg(t::border().opacity(0.18))
                            .border(px(1.0))
                            .border_color(t::border())
                            .test_id(&row_tid)
                            .child(detail_col)
                            .child(k::btn_small_loading(
                                "删除",
                                "删除中…",
                                busy_sig,
                                k::BtnKind::Danger,
                                &del_tid,
                                move || st_d.delete_policy_rule(&rid),
                            ))
                            .into_element()
                    },
                )),
        )
}

fn mcp_servers_card(st: Store) -> View {
    let st_ref = st.clone();
    let st_transport = st.clone();
    let st_is_stdio = st.clone();
    let st_is_http = st.clone();
    let st_stdio_fields = st.clone();
    let st_http_fields = st.clone();
    let st_editing = st.clone();
    let st_cancel = st.clone();
    let st_save = st.clone();
    let st_stat = st.clone();
    let st_empty = st.clone();
    let st_list = st.clone();
    let st_toggle = st.clone();
    let st_edit = st.clone();
    let st_del = st.clone();

    card()
        .p(px(16.0))
        .flex_col()
        .gap(px(10.0))
        .test_id("mcp-servers-card")
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(k::heading("MCP Servers 工具注册表", 14.0))
                .child(k::btn_small(
                    "刷新列表",
                    k::BtnKind::Ghost,
                    "btn-refresh-mcp-servers",
                    move || st_ref.load_mcp_servers(),
                )),
        )
        .child(k::text_label(
            "为 ACP 会话注册 stdio、HTTP 或 SSE MCP 服务器；stdio 仅允许在本地 UDS 通道管理，环境变量与请求头在读取时自动脱敏。",
            11.3,
            t::text_muted(),
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(k::select_pills(
                    &[
                        ("stdio", "stdio (本地命令)"),
                        ("http", "HTTP"),
                        ("sse", "SSE"),
                    ],
                    st.settings.mcp_transport,
                    move |v| st_transport.set_mcp_transport(v),
                    "mcp-transport-",
                )),
        )
        .child(
            view()
                .flex_row()
                .items_end()
                .gap(px(8.0))
                .child(
                    k::labeled_text_field(
                        "服务器名称",
                        st.settings.mcp_name,
                        "例如 filesystem 或 docs-mcp",
                        "input-mcp-name",
                        false,
                        34.0,
                    )
                    .flex_1(),
                )
                .child(
                    k::labeled_text_field(
                        "工作区作用域（留空为全局）",
                        st.settings.mcp_workspace,
                        "/path/to/workspace",
                        "input-mcp-workspace",
                        false,
                        34.0,
                    )
                    .flex_1(),
                ),
        )
        .child(when(
            move || st_is_stdio.settings.mcp_transport.get() == "stdio",
            move || {
                let sf = st_stdio_fields.clone();
                view()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_row()
                            .items_end()
                            .gap(px(8.0))
                            .child(
                                k::labeled_text_field(
                                    "启动命令 (command)",
                                    sf.settings.mcp_command,
                                    "例如 npx 或 /usr/local/bin/mcp-server",
                                    "input-mcp-command",
                                    false,
                                    34.0,
                                )
                                .flex_1(),
                            )
                            .child(
                                k::labeled_text_field(
                                    "命令参数 (args，空格分隔)",
                                    sf.settings.mcp_args,
                                    "-y @modelcontextprotocol/server-filesystem .",
                                    "input-mcp-args",
                                    false,
                                    34.0,
                                )
                                .flex_1(),
                            ),
                    )
                    .child(k::labeled_text_field(
                        "环境变量（每行 KEY=VALUE，已脱敏值将自动保留）",
                        sf.settings.mcp_env,
                        "API_KEY=...",
                        "input-mcp-env",
                        true,
                        48.0,
                    ))
                    .into_element()
            },
        ))
        .child(when(
            move || st_is_http.settings.mcp_transport.get() != "stdio",
            move || {
                let hf = st_http_fields.clone();
                view()
                    .flex_col()
                    .gap(px(8.0))
                    .child(k::labeled_text_field(
                        "服务 URL (http:// 或 https://)",
                        hf.settings.mcp_url,
                        "https://mcp.example.com/v1",
                        "input-mcp-url",
                        false,
                        34.0,
                    ))
                    .child(k::labeled_text_field(
                        "HTTP 请求头（每行 Header: Value，已脱敏值将自动保留）",
                        hf.settings.mcp_headers,
                        "Authorization: Bearer ...",
                        "input-mcp-headers",
                        true,
                        48.0,
                    ))
                    .into_element()
            },
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(k::btn(
                    "保存 MCP 服务器",
                    k::BtnKind::Primary,
                    "btn-save-mcp-server",
                    move || st_save.save_mcp_server(),
                ))
                .child(when(
                    move || !st_editing.settings.mcp_edit_id.get().is_empty(),
                    move || {
                        let sc = st_cancel.clone();
                        k::btn_small(
                            "取消编辑",
                            k::BtnKind::Ghost,
                            "btn-cancel-mcp-edit",
                            move || sc.cancel_edit_mcp_server(),
                        )
                        .into_element()
                    },
                )),
        )
        .child(k::text_label_dyn(
            move || k::sh(st_stat.settings.mcp_status.get()),
            11.3,
            t::text_sec(),
        ))
        .child(k::divider())
        .child(when(
            move || st_empty.settings.mcp_servers.get().is_empty(),
            || {
                k::text_label(
                    "暂无已注册 MCP 服务器。添加后将在启动或恢复 ACP 会话时自动注入。",
                    11.5,
                    t::text_muted(),
                )
                .into_element()
            },
        ))
        .child(
            view()
                .flex_col()
                .gap(px(6.0))
                .test_id("mcp-servers-list")
                .child(each(
                    move || st_list.settings.mcp_servers.get(),
                    |s: &crate::types::McpServerEntry| s.id.clone(),
                    move |item: ReadSignal<crate::types::McpServerEntry>, _| -> AnyElement {
                        let srv = item.get();
                        let srv_toggle = srv.clone();
                        let srv_edit = srv.clone();
                        let sid = srv.id.clone();
                        let st_t = st_toggle.clone();
                        let st_e = st_edit.clone();
                        let st_d = st_del.clone();

                        let transport_badge = srv.transport.to_uppercase();
                        let status_badge = if srv.enabled { "已启用" } else { "已停用" };
                        let status_tone = if srv.enabled { "ok" } else { "muted" };
                        let target = if srv.transport == "stdio" {
                            let cmd = srv.command.clone().unwrap_or_default();
                            if srv.args.is_empty() {
                                cmd
                            } else {
                                format!("{} {}", cmd, srv.args.join(" "))
                            }
                        } else {
                            srv.url.clone().unwrap_or_default()
                        };
                        let scope_desc = srv
                            .workspace_root
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .map(|ws| format!("工作区: {ws}"))
                            .unwrap_or_else(|| "全局".to_string());
                        let meta_line = if srv.secret_count > 0 {
                            format!("{scope_desc} · {} 项密钥已脱敏", srv.secret_count)
                        } else {
                            scope_desc
                        };
                        let row_tid = format!("mcp-server-row-{}", srv.id);
                        let toggle_tid = format!("btn-toggle-mcp-{}", srv.id);
                        let edit_tid = format!("btn-edit-mcp-{}", srv.id);
                        let del_tid = format!("btn-delete-mcp-{}", srv.id);
                        let toggle_label = if srv.enabled { "停用" } else { "启用" };

                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(8.0))
                            .bg(t::border().opacity(0.18))
                            .border(px(1.0))
                            .border_color(t::border())
                            .test_id(&row_tid)
                            .child(
                                view()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                text(srv.name.clone())
                                                    .text_size(px(12.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t::text()),
                                            )
                                            .child(
                                                view()
                                                    .px(px(6.0))
                                                    .py(px(1.5))
                                                    .rounded(px(4.0))
                                                    .bg(t::accent().opacity(0.14))
                                                    .child(
                                                        text(transport_badge)
                                                            .text_size(px(10.0))
                                                            .text_color(t::accent()),
                                                    ),
                                            )
                                            .child(
                                                view()
                                                    .px(px(6.0))
                                                    .py(px(1.5))
                                                    .rounded(px(4.0))
                                                    .bg(t::tone_bg(status_tone))
                                                    .child(
                                                        text(status_badge)
                                                            .text_size(px(10.0))
                                                            .text_color(t::tone_color(status_tone)),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        text(target)
                                            .text_size(px(11.3))
                                            .font_family("SF Mono, Menlo, monospace")
                                            .text_color(t::text_sec()),
                                    )
                                    .child(k::text_label(meta_line, 10.6, t::text_muted())),
                            )
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(k::btn_small(
                                        toggle_label,
                                        k::BtnKind::Ghost,
                                        &toggle_tid,
                                        move || st_t.toggle_mcp_server(&srv_toggle),
                                    ))
                                    .child(k::btn_small(
                                        "编辑",
                                        k::BtnKind::Secondary,
                                        &edit_tid,
                                        move || st_e.edit_mcp_server(&srv_edit),
                                    ))
                                    .child(k::btn_small(
                                        "删除",
                                        k::BtnKind::Danger,
                                        &del_tid,
                                        move || st_d.delete_mcp_server(&sid),
                                    )),
                            )
                            .into_element()
                    },
                )),
        )
}
