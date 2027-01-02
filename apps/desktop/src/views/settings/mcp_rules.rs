use crate::state::{DesktopIntent, Store};
use crate::theme as t;
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_core::prelude::*;

pub(super) fn allowlist_rules_card(st: Store) -> View {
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
                    st.policy_rule_scope(),
                    move |v| st_scope.dispatch(DesktopIntent::SetPolicyRuleScope(v)),
                    "policy-scope-",
                )),
        )
        .child(when(
            move || st_scope_ws.policy_rule_scope().get() != "global",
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
                    st.policy_rule_busy(),
                    k::BtnKind::Primary,
                    "btn-add-policy-rule",
                    move || st_add.add_policy_rule(),
                )),
        )
        .child({
            let st_t = st_stat.clone();
            let st_col = st_stat.clone();
            k::live_text_status(
                move || k::sh(st_t.policy_rule_status().get()),
                11.3,
                t::text_sec(),
            )
            .test_id("policy-rule-status")
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || match st_col.policy_rule_status_tone().get().as_str() {
                "bad" => t::bad(),
                "ok" => t::ok(),
                _ => t::text_sec(),
            })
        })
        .child(k::divider())
        .child(when(
            move || st_empty.policy_rules().get().is_empty(),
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
                    move || st_list.policy_rules().get(),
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
                        let busy_sig = st_d.policy_rule_busy();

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

pub(super) fn mcp_servers_card(st: Store) -> View {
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
                    st.mcp_transport(),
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
            move || st_is_stdio.mcp_transport().get() == "stdio",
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
            move || st_is_http.mcp_transport().get() != "stdio",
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
                    move || !st_editing.mcp_edit_id().get().is_empty(),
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
            move || k::sh(st_stat.mcp_status().get()),
            11.3,
            t::text_sec(),
        ))
        .child(k::divider())
        .child(when(
            move || st_empty.mcp_servers().get().is_empty(),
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
                    move || st_list.mcp_servers().get(),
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
