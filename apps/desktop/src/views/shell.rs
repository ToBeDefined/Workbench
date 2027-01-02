use crate::state::Store;
use crate::theme as t;
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_core::element::desktop::window as app_window;
use nsh_core::prelude::*;

fn shell_modal_state(st: &Store) -> crate::store_logic::ShellModalState {
    crate::store_logic::ShellModalState {
        cancel_modal_open: st.gates.cancel_modal_open.get(),
        shortcuts_modal_open: st.conn.shortcuts_modal_open.get(),
        theme_modal_open: st.conn.theme_modal_open.get(),
        omni_open: st.omni.omni_open.get(),
        composer_open: st.launch.composer_open.get(),
        step_up_open: st.settings.step_up_open.get(),
        mr_draft_open: st.mr.mr_draft_open.get(),
        shot_zoom_open: st.mobile.shot_zoom_open.get(),
        wf_node_modal_open: st.wf.wf_node_modal_open.get(),
        wf_remove_open: st.wf.wf_remove_open.get(),
        rewind_modal_open: st.gates.rewind_modal_open.get(),
        fork_modal_open: st.gates.fork_modal_open.get(),
        diff_discard_open: !st.diff.diff_discard_target.get().is_empty(),
        workflow_studio_active: st.nav.active_tab.get() == "workflow_studio",
        studio_blocking_modal: st.studio_has_blocking_modal_in_window("main"),
    }
}

pub fn app_shell(st: Store) -> AnyElement {
    let st_k = st.clone();
    let st_b = st.clone();
    let st_n = st.clone();
    let st_esc = st.clone();
    let st_enter = st.clone();

    on_key_with(
        "mod+enter",
        nsh_core::element::KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| {
            use crate::store_logic::EnterAction;
            let action = crate::store_logic::resolve_mod_enter_action(
                st_enter.omni.omni_open.get() && st_enter.omni.omni_dispatch_mode.get(),
                st_enter.launch.composer_open.get(),
                &st_enter.nav.active_tab.get(),
                !st_enter.nav.selected_id.get().is_empty(),
            );
            match action {
                EnterAction::OmniLaunch => st_enter.launch_omni(),
                EnterAction::ComposerLaunch => st_enter.launch_from_composer(),
                EnterAction::SteerSubmit => {
                    let other_modal_open = shell_modal_state(&st_enter).has_blocking_modal();
                    if !other_modal_open && !st_enter.mission.steer_text.get().trim().is_empty() {
                        st_enter.submit_steer();
                    }
                }
                EnterAction::None => {}
            }
        },
    );

    on_key("mod+k", move |_| {
        if st_k.omni.omni_open.get() {
            st_k.close_omni_palette();
        } else {
            st_k.open_omni_palette();
        }
    });
    on_key("mod+b", move |_| {
        let open = !st_b.nav.sidebar_open.get();
        st_b.nav.sidebar_open.set(open);
    });
    on_key("mod+n", move |_| {
        st_n.open_composer();
    });
    {
        let st_settings = st.clone();
        on_key("mod+,", move |_| {
            st_settings.set_tab("settings");
        });
        let st_find = st.clone();
        on_key("mod+shift+f", move |_| {
            st_find.focus_sidebar_search();
        });
        let st_help_mod = st.clone();
        on_key("mod+/", move |_| {
            st_help_mod.toggle_shortcuts_modal();
        });
    }
    on_key_with(
        "escape",
        nsh_core::element::KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| {
            use crate::store_logic::EscapeAction;
            match crate::store_logic::resolve_escape_action(shell_modal_state(&st_esc)) {
                EscapeAction::DismissCancelModal => st_esc.dismiss_cancel_modal(),
                EscapeAction::CloseShortcutsModal => st_esc.close_shortcuts_modal(),
                EscapeAction::CloseThemeModal => st_esc.conn.theme_modal_open.set(false),
                EscapeAction::CloseOmni => {
                    if st_esc.omni.omni_dispatch_mode.get() {
                        st_esc.exit_omni_dispatch_mode();
                    } else {
                        st_esc.close_omni_palette();
                    }
                }
                EscapeAction::CloseComposer => st_esc.close_composer(),
                EscapeAction::CloseStepUp => st_esc.settings.step_up_open.set(false),
                EscapeAction::CloseMrDraft => st_esc.close_draft_pr_modal(),
                EscapeAction::CloseShotZoom => st_esc.mobile.shot_zoom_open.set(false),
                EscapeAction::CloseWfNodeModal => st_esc.wf.wf_node_modal_open.set(false),
                EscapeAction::CancelWfRemove => st_esc.cancel_wf_remove(),
                EscapeAction::CancelRewind => st_esc.cancel_rewind(),
                EscapeAction::CancelFork => st_esc.cancel_fork(),
                EscapeAction::CancelDiscardDiffFile => st_esc.cancel_discard_diff_file(),
                EscapeAction::WorkflowStudio => {
                    st_esc.studio_escape_action_in_window("main");
                }
                EscapeAction::None => {}
            }
        },
    );

    register_studio_shortcuts(st.clone(), "main", KeyScope::default());

    {
        let key_opts_ne = || nsh_core::element::KeyOptions {
            when: nsh_core::keymap::When::NotEditing,
            ..Default::default()
        };
        let st_help_q = st.clone();
        on_key_with("shift+/", key_opts_ne(), move |_| {
            if !shell_modal_state(&st_help_q).has_blocking_modal() {
                st_help_q.open_shortcuts_modal();
            }
        });
        for key in ["1", "2", "3", "4", "5"] {
            let st_d = st.clone();
            on_key_with(key, key_opts_ne(), move |_| {
                if let Some(detail_tab) = crate::store_logic::resolve_detail_tab_shortcut(
                    key,
                    &st_d.effective_tab(),
                    !st_d.nav.selected_id.get().is_empty(),
                    shell_modal_state(&st_d),
                ) {
                    st_d.set_detail_tab(detail_tab);
                }
            });
        }
    }

    let st_sb_cond = st.clone();
    let st_sb_body = st.clone();

    let main_col = view()
        .flex_1()
        .w_full()
        .h_full()
        .flex_col()
        .bg(t::bg())
        .child(
            view()
                .w_full()
                .flex_none()
                .child(super::titlebar::unified_titlebar(st.clone())),
        )
        .child(disconnected_banner(st.clone()))
        .child(
            view()
                .flex_1()
                .w_full()
                .flex_row()
                .overflow_hidden()
                .child(when(
                    move || {
                        st_sb_cond.nav.sidebar_open.get()
                            && st_sb_cond.nav.active_tab.get() != "workflow_studio"
                    },
                    move || {
                        let m = motion().entering(MotionPreset::FadeInLeft);
                        view()
                            .h_full()
                            .bind_motion(&m)
                            .child(super::task_nav::task_sidebar(st_sb_body.clone()))
                            .into_element()
                    },
                ))
                .child(
                    view()
                        .flex_1()
                        .h_full()
                        .flex_col()
                        .overflow_hidden()
                        .child(main_router(st.clone())),
                ),
        )
        .child(status_strip(st.clone()));

    let mut root = view()
        .relative()
        .flex_1()
        .w_full()
        .h_full()
        .overflow_hidden()
        .bg(t::bg())
        .child(main_col);

    for m in super::modals::all_modals(st.clone()) {
        root = root.child(m);
    }
    root = root.child(toast_overlay(st.clone()));
    root = root.child(detached_windows(st));
    root.into_element()
}

fn main_router(st: Store) -> AnyElement {
    let st_task_cond = st.clone();
    let st_task_body = st.clone();
    let st_board_cond = st.clone();
    let st_board_body = st.clone();
    let st_pool_c = st.clone();
    let st_pool = st.clone();
    let st_mr_c = st.clone();
    let st_mr = st.clone();
    let st_code_c = st.clone();
    let st_code = st.clone();
    let st_settings_c = st.clone();
    let st_settings = st.clone();
    let st_studio_c = st.clone();
    let st_studio_b = st.clone();

    view()
        .flex_1()
        .h_full()
        .w_full()
        .child(when(
            move || st_task_cond.effective_tab() == "task",
            move || super::task_workspace::task_workspace(st_task_body.clone()).into_element(),
        ))
        .child(when(
            move || st_board_cond.effective_tab() == "board",
            move || {
                view()
                    .flex_1()
                    .h_full()
                    .p(px(14.0))
                    .child(super::board::board_view(st_board_body.clone()))
                    .into_element()
            },
        ))
        .child(when(
            move || st_pool_c.effective_tab() == "pool",
            move || {
                view()
                    .flex_1()
                    .h_full()
                    .p(px(14.0))
                    .child(super::pool_mobile::pool_view(st_pool.clone()))
                    .into_element()
            },
        ))
        .child(when(
            move || st_mr_c.effective_tab() == "mr",
            move || {
                let st_cap_c = st_mr.clone();
                let st_ok = st_mr.clone();
                let st_unavail = st_mr.clone();
                view()
                    .flex_1()
                    .h_full()
                    .p(px(14.0))
                    .child(when(
                        move || {
                            st_cap_c.supports_feature(workstation_desktop_core::DesktopFeature::Mr)
                        },
                        move || super::mr_code::mr_view(st_ok.clone()).into_element(),
                    ))
                    .child(when(
                        {
                            let s = st_mr.clone();
                            move || {
                                !s.supports_feature(workstation_desktop_core::DesktopFeature::Mr)
                            }
                        },
                        move || {
                            capability_unavailable_card(
                                st_unavail.clone(),
                                workstation_desktop_core::DesktopFeature::Mr,
                            )
                            .into_element()
                        },
                    ))
                    .into_element()
            },
        ))
        .child(when(
            move || st_code_c.effective_tab() == "code",
            move || {
                let st_cap_c = st_code.clone();
                let st_ok = st_code.clone();
                let st_unavail = st_code.clone();
                view()
                    .flex_1()
                    .h_full()
                    .p(px(14.0))
                    .child(when(
                        move || {
                            st_cap_c
                                .supports_feature(workstation_desktop_core::DesktopFeature::Code)
                        },
                        move || super::mr_code::code_view(st_ok.clone()).into_element(),
                    ))
                    .child(when(
                        {
                            let s = st_code.clone();
                            move || {
                                !s.supports_feature(workstation_desktop_core::DesktopFeature::Code)
                            }
                        },
                        move || {
                            capability_unavailable_card(
                                st_unavail.clone(),
                                workstation_desktop_core::DesktopFeature::Code,
                            )
                            .into_element()
                        },
                    ))
                    .into_element()
            },
        ))
        .child(when(
            move || st_settings_c.effective_tab() == "settings",
            move || {
                view()
                    .flex_1()
                    .h_full()
                    .p(px(14.0))
                    .child(super::settings::settings_view(st_settings.clone()))
                    .into_element()
            },
        ))
        .child(when(
            move || st_studio_c.effective_tab() == "workflow_studio",
            move || {
                let st_cap_c = st_studio_b.clone();
                let st_ok = st_studio_b.clone();
                let st_unavail = st_studio_b.clone();
                view()
                    .flex_1()
                    .h_full()
                    .w_full()
                    .child(when(
                        move || {
                            st_cap_c.supports_feature(
                                workstation_desktop_core::DesktopFeature::WorkflowStudio,
                            )
                        },
                        move || super::workflow_studio::studio_root(st_ok.clone()).into_element(),
                    ))
                    .child(when(
                        {
                            let s = st_studio_b.clone();
                            move || {
                                !s.supports_feature(
                                    workstation_desktop_core::DesktopFeature::WorkflowStudio,
                                )
                            }
                        },
                        move || {
                            view()
                                .flex_1()
                                .h_full()
                                .p(px(14.0))
                                .child(capability_unavailable_card(
                                    st_unavail.clone(),
                                    workstation_desktop_core::DesktopFeature::WorkflowStudio,
                                ))
                                .into_element()
                        },
                    ))
                    .into_element()
            },
        ))
        .into_element()
}

pub(crate) fn capability_unavailable_card(
    st: Store,
    feature: workstation_desktop_core::DesktopFeature,
) -> View {
    let st_btn = st.clone();
    view()
        .flex_1()
        .w_full()
        .h_full()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(
            card()
                .test_id("capability-unavailable-card")
                .max_w(px(520.0))
                .w_full()
                .p(px(24.0))
                .flex_col()
                .gap(px(12.0))
                .child(k::pill("当前服务未启用此能力", "warn"))
                .child(k::heading(format!("{} 暂不可用", feature.title_zh()), 16.0))
                .child(
                    text(feature.unavailable_description_zh())
                        .text_size(px(12.5))
                        .text_color(t::text_sec())
                        .line_height(px(19.0)),
                )
                .child(view().pt(px(4.0)).flex_row().gap(px(8.0)).child(k::btn(
                    "前往连接与设置",
                    k::BtnKind::Primary,
                    "btn-capability-open-settings",
                    move || {
                        st_btn.open_settings_section("connection");
                    },
                ))),
        )
}

pub(crate) fn driver_picker(
    st: Store,
    options_fn: impl Fn() -> Vec<workstation_desktop_core::DriverOption> + Clone + 'static,
    selected: Signal<String>,
    on_select: impl Fn(String) + 'static,
    prefix: &str,
) -> View {
    let opts_for_pills = options_fn.clone();
    let opts_for_hint_cond = options_fn.clone();
    let opts_for_hint_txt = options_fn;
    let hint_tid = format!("{prefix}unavailable-hint");
    let btn_tid = format!("{prefix}open-settings");
    let st_btn = st.clone();

    view()
        .flex_col()
        .gap(px(6.0))
        .child(k::select_pills_dynamic_rich(
            move || {
                opts_for_pills()
                    .into_iter()
                    .map(|opt| {
                        if opt.available {
                            k::SelectPillOption::available(opt.value, opt.label)
                        } else {
                            k::SelectPillOption::unavailable(opt.value, opt.label)
                        }
                    })
                    .collect()
            },
            selected,
            on_select,
            prefix,
        ))
        .child(when(
            move || opts_for_hint_cond().iter().any(|o| !o.available),
            move || {
                let opts_t = opts_for_hint_txt.clone();
                let st_nav = st_btn.clone();
                let h_tid = hint_tid.clone();
                let b_tid = btn_tid.clone();
                view()
                    .test_id(&h_tid)
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        text(move || {
                            let reasons: Vec<String> = opts_t()
                                .into_iter()
                                .filter(|o| !o.available)
                                .map(|o| {
                                    o.unavailable_reason
                                        .unwrap_or_else(|| format!("{} 未就绪", o.label))
                                })
                                .collect();
                            k::sh(format!(
                                "部分驱动不可用：{}，请先检查服务端配置。",
                                reasons.join("；")
                            ))
                        })
                        .text_size(px(11.0))
                        .text_color(t::text_muted()),
                    )
                    .child(k::btn_small(
                        "前往连接与设置",
                        k::BtnKind::Ghost,
                        &b_tid,
                        move || {
                            st_nav.close_composer();
                            st_nav.open_settings_section("connection");
                        },
                    ))
                    .into_element()
            },
        ))
}

fn disconnected_banner(st: Store) -> AnyElement {
    let st_cond = st.clone();
    let st_body = st.clone();
    k::live_alert()
        .w_full()
        .flex_none()
        .test_id("banner-disconnected-live")
        .child(when(
            move || {
                st_cond.effective_connection_state()
                    == workstation_desktop_core::ConnectionState::Disconnected
            },
            move || {
                let st_title = st_body.clone();
                let st_ep = st_body.clone();
                let st_err_cond = st_body.clone();
                let st_err_txt = st_body.clone();
                let st_local_btn_cond = st_body.clone();
                let st_remote_btn_cond = st_body.clone();
                let st_cmd_cond = st_body.clone();
                let st_cmd_txt = st_body.clone();
                let st_copy = st_body.clone();
                let st_retry = st_body.clone();
                let st_switch_local = st_body.clone();
                let st_settings = st_body.clone();

                view()
                    .w_full()
                    .flex_none()
                    .px(px(14.0))
                    .py(px(9.0))
                    .bg(t::bad().opacity(0.11))
                    .border_b(px(1.0))
                    .border_color(t::bad().opacity(0.35))
                    .test_id("banner-disconnected")
                    .child(
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                view()
                                    .w_full()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.0))
                                    .child(
                                        view()
                                            .flex_1()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                view()
                                                    .size(px(8.0))
                                                    .rounded_full()
                                                    .bg(t::bad())
                                                    .flex_none(),
                                            )
                                            .child(
                                                text(move || {
                                                    if st_title.conn.conn_mode.get() == "wss" {
                                                        k::sh(crate::ui_copy::STATUS_REMOTE_DISCONNECTED)
                                                    } else {
                                                        k::sh(crate::ui_copy::STATUS_LOCAL_DISCONNECTED)
                                                    }
                                                })
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t::bad())
                                                .flex_none(),
                                            )
                                            .child(
                                                text(move || {
                                                    let mode_lbl =
                                                        if st_ep.conn.conn_mode.get() == "wss" {
                                                            "远程"
                                                        } else {
                                                            "本地"
                                                        };
                                                    k::sh(format!(
                                                        "{mode_lbl} · {}",
                                                        st_ep.conn.conn_endpoint.get()
                                                    ))
                                                })
                                                .text_size(px(11.5))
                                                .font_family("SF Mono, Menlo, monospace")
                                                .text_color(t::text_sec())
                                                .number_of_lines(1),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .flex_none()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(when(
                                                move || {
                                                    st_local_btn_cond.conn.conn_mode.get() != "wss"
                                                },
                                                move || {
                                                    let sc = st_copy.clone();
                                                    k::btn_small(
                                                        "复制启动命令",
                                                        k::BtnKind::Secondary,
                                                        "btn-banner-copy-cmd",
                                                        move || {
                                                            let sock = sc.local_socket_path();
                                                            let cmd = format!(
                                                                "workstation-server serve --socket {sock}"
                                                            );
                                                            spawn(async move {
                                                                let _ = set_clipboard_text(cmd).await;
                                                            });
                                                            sc.set_notice(
                                                                "已复制本地服务启动命令到剪贴板",
                                                                "ok",
                                                            );
                                                        },
                                                    )
                                                    .into_element()
                                                },
                                            ))
                                            .child(when(
                                                move || {
                                                    st_remote_btn_cond.conn.conn_mode.get() == "wss"
                                                },
                                                move || {
                                                    let sl = st_switch_local.clone();
                                                    k::btn_small(
                                                        "切换到本地服务",
                                                        k::BtnKind::Secondary,
                                                        "btn-banner-switch-local",
                                                        move || {
                                                            let sock = sl.local_socket_path();
                                                            sl.connect_local(&sock);
                                                        },
                                                    )
                                                    .into_element()
                                                },
                                            ))
                                            .child(k::btn_small(
                                                "重试连接",
                                                k::BtnKind::Primary,
                                                "btn-banner-retry",
                                                move || {
                                                    st_retry.retry_connection();
                                                },
                                            ))
                                            .child(k::btn_small(
                                                "打开设置",
                                                k::BtnKind::Ghost,
                                                "btn-banner-open-settings",
                                                move || {
                                                    st_settings.open_settings_section("connection");
                                                },
                                            )),
                                    ),
                            )
                            .child(
                                view()
                                    .w_full()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.0))
                                    .child(view().flex_1().child(when(
                                        move || !st_err_cond.conn.last_conn_error.get().is_empty(),
                                        move || {
                                            let st_et = st_err_txt.clone();
                                            text(move || {
                                                k::sh(format!(
                                                    "错误详情：{}",
                                                    st_et.conn.last_conn_error.get()
                                                ))
                                            })
                                            .text_size(px(11.2))
                                            .text_color(t::bad())
                                            .test_id("banner-conn-error")
                                            .into_element()
                                        },
                                    )))
                                    .child(when(
                                        move || st_cmd_cond.conn.conn_mode.get() != "wss",
                                        move || {
                                            let st_c = st_cmd_txt.clone();
                                            text(move || {
                                                let sock = st_c.local_socket_path();
                                                k::sh(format!(
                                                    "启动命令：workstation-server serve --socket {sock}"
                                                ))
                                            })
                                            .text_size(px(10.8))
                                            .font_family("SF Mono, Menlo, monospace")
                                            .text_color(t::text_muted())
                                            .flex_none()
                                            .into_element()
                                        },
                                    )),
                            ),
                    )
                    .into_element()
            },
        ))
        .into_element()
}

fn status_strip(st: Store) -> View {
    let st_txt = st.clone();
    let st_col_dot = st.clone();
    let st_col_txt = st.clone();
    let st_diag_cond = st.clone();
    let st_diag_body = st.clone();
    view()
        .w_full()
        .h(px(26.0))
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(14.0))
        .bg(t::bg_side())
        .border_t(px(1.0))
        .border_color(t::hairline())
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(14.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(view().size(px(6.0)).rounded_full().bg(move || {
                            match st_col_dot.effective_connection_state() {
                                workstation_desktop_core::ConnectionState::Connected => t::ok(),
                                workstation_desktop_core::ConnectionState::Connecting => t::warn(),
                                workstation_desktop_core::ConnectionState::Disconnected => t::bad(),
                            }
                        }))
                        .child(
                            text(move || {
                                let is_remote = st_txt.conn.conn_mode.get() == "wss";
                                match st_txt.effective_connection_state() {
                                    workstation_desktop_core::ConnectionState::Connected => {
                                        if is_remote {
                                            k::sh(crate::ui_copy::STATUS_REMOTE_CONNECTED)
                                        } else {
                                            k::sh(crate::ui_copy::STATUS_LOCAL_CONNECTED)
                                        }
                                    }
                                    workstation_desktop_core::ConnectionState::Connecting => {
                                        if is_remote {
                                            k::sh(crate::ui_copy::STATUS_REMOTE_CONNECTING)
                                        } else {
                                            k::sh(crate::ui_copy::STATUS_LOCAL_CONNECTING)
                                        }
                                    }
                                    workstation_desktop_core::ConnectionState::Disconnected => {
                                        if is_remote {
                                            k::sh(crate::ui_copy::STATUS_REMOTE_DISCONNECTED)
                                        } else {
                                            k::sh(crate::ui_copy::STATUS_LOCAL_DISCONNECTED)
                                        }
                                    }
                                }
                            })
                            .test_id("status-connection-label")
                            .text_size(px(10.8))
                            .text_color(move || {
                                match st_col_txt.effective_connection_state() {
                                    workstation_desktop_core::ConnectionState::Connected => {
                                        t::text_sec()
                                    }
                                    workstation_desktop_core::ConnectionState::Connecting => {
                                        t::warn()
                                    }
                                    workstation_desktop_core::ConnectionState::Disconnected => {
                                        t::bad()
                                    }
                                }
                            }),
                        ),
                )
                .child(k::text_label(
                    crate::ui_copy::STATUS_SHORTCUTS,
                    10.5,
                    t::text_muted(),
                )),
        )
        .child(when(
            move || st_diag_cond.settings.dev_diagnostics.get(),
            move || {
                let s = st_diag_body.clone();
                text(move || {
                    k::sh(format!(
                        "{} · {}",
                        s.conn.conn_mode.get().to_uppercase(),
                        s.conn.conn_endpoint.get()
                    ))
                })
                .text_size(px(10.2))
                .font_family("SF Mono, Menlo, monospace")
                .text_color(t::text_muted())
                .test_id("status-dev-endpoint")
                .into_element()
            },
        ))
}

fn toast_overlay(st: Store) -> AnyElement {
    let st_cond = st.clone();
    let st_txt = st.clone();
    let st_close = st.clone();
    let st_col = st.clone();
    let st_tone = st.clone();
    let st_top = st.clone();
    k::live_region_for_tone(move || k::is_assertive_tone(&st_tone.conn.notice_tone.get()))
        .absolute()
        .top(move || {
            if st_top.effective_connection_state()
                == workstation_desktop_core::ConnectionState::Disconnected
            {
                px(148.0)
            } else if matches!(st_top.effective_tab().as_str(), "workflow_studio" | "task") {
                px(164.0)
            } else {
                px(54.0)
            }
        })
        .right(px(20.0))
        .z_index(3000)
        .max_w(px(560.0))
        .test_id("toast-live-region")
        .child(when(
            move || st_cond.conn.toast_visible.get(),
            move || {
                let st_t = st_txt.clone();
                let st_c = st_close.clone();
                let st_d = st_col.clone();
                let st_badge_bg = st_col.clone();
                let st_badge_bd = st_col.clone();
                let st_badge_txt = st_col.clone();
                let st_badge_col = st_col.clone();
                let m = motion().entering(MotionPreset::SlideInDown);
                view()
                    .max_w(px(560.0))
                    .test_id("toast-overlay")
                    .bind_motion(&m)
                    .child(
                        card()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .px(px(14.0))
                            .py(px(9.0))
                            .bg(t::modal_bg())
                            .border_color(move || {
                                t::tone_color(&st_d.conn.notice_tone.get()).opacity(0.45)
                            })
                            .shadow_lg()
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded_full()
                                    .bg(move || t::tone_bg(&st_badge_bg.conn.notice_tone.get()))
                                    .border(px(1.0))
                                    .border_color(move || {
                                        t::tone_color(&st_badge_bd.conn.notice_tone.get())
                                            .opacity(0.28)
                                    })
                                    .flex_none()
                                    .child(
                                        text(move || {
                                            k::sh(k::notice_tone_prefix(
                                                &st_badge_txt.conn.notice_tone.get(),
                                            ))
                                        })
                                        .text_size(px(10.8))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || {
                                            t::tone_color(&st_badge_col.conn.notice_tone.get())
                                        })
                                        .number_of_lines(1),
                                    ),
                            )
                            .child(
                                text(move || k::sh(st_t.conn.notice.get()))
                                    .text_size(px(12.0))
                                    .text_color(t::text())
                                    .max_w(px(400.0)),
                            )
                            .child(k::icon_button(
                                Some(k::icon_glyph("×", t::text_sec(), 12.5).into_element()),
                                "关闭",
                                "关闭提示",
                                k::BtnKind::Ghost,
                                "btn-dismiss-toast",
                                move || {
                                    st_c.dismiss_toast();
                                },
                            )),
                    )
                    .into_element()
            },
        ))
        .into_element()
}

fn detached_windows(st: Store) -> AnyElement {
    let st_d_c = st.clone();
    let st_d_b = st.clone();
    let st_d_sync = st.clone();
    let st_d_ref = st.clone();

    let st_t_c = st.clone();
    let st_t_b = st.clone();
    let st_t_sync = st.clone();

    let st_b_c = st.clone();
    let st_b_b = st.clone();
    let st_b_sync = st.clone();

    let st_ws_c = st.clone();
    let st_ws_sync = st.clone();
    let st_ws_b = st.clone();

    view()
        .child(when(
            move || st_d_c.windows.diff_window_open.get(),
            move || {
                app_window()
                    .id("nsh-detached-diff")
                    .title("Workstation · 独立 Diff 审阅")
                    .default_size(size(px(1240.0), px(840.0)))
                    .open(true)
                    .on_open_change({
                        let s = st_d_sync.clone();
                        move |e| s.windows.diff_window_open.set(e.open)
                    })
                    .content({
                        let st_ref_cb = st_d_ref.clone();
                        let st_d_body_local = st_d_b.clone();
                        move || {
                            let st_cb = st_ref_cb.clone();
                            let st_arg = st_ref_cb.clone();
                            let st_s = st_d_body_local.clone();
                            view()
                                .flex_1()
                                .bg(t::bg())
                                .p(px(12.0))
                                .child(super::diff_panel::diff_panel(
                                    st_s.diff.diff_files,
                                    st_s.diff.diff_patch,
                                    st_s.diff.diff_summary,
                                    st_s.diff.diff_sel,
                                    st_s.diff.diff_all_files,
                                    st_s.diff.diff_layout,
                                    st_s.diff.diff_loading,
                                    st_s.diff.diff_error,
                                    "工作区干净 · 暂无文件差异",
                                    "任务产生代码改动或修改文件后，可在此查看 Split / Unified Diff 并执行暂存与评审",
                                    move || st_cb.load_diff(),
                                    None,
                                    st_arg,
                                    "win-",
                                    true,
                                ))
                                .into_element()
                        }
                    })
                    .into_element()
            },
        ))
        .child(when(
            move || st_t_c.windows.term_window_open.get(),
            move || {
                app_window()
                    .id("nsh-detached-term")
                    .title("Workstation · 交互式终端")
                    .default_size(size(px(1000.0), px(680.0)))
                    .open(true)
                    .on_open_change({
                        let s = st_t_sync.clone();
                        move |e| s.windows.term_window_open.set(e.open)
                    })
                    .content({
                        let st_b = st_t_b.clone();
                        move || {
                            view()
                                .flex_1()
                                .bg(t::bg())
                                .p(px(10.0))
                                .child(super::terminal_view::terminal_panel(
                                    st_b.clone(),
                                    None,
                                    true,
                                ))
                                .into_element()
                        }
                    })
                    .into_element()
            },
        ))
        .child(when(
            move || st_b_c.windows.board_window_open.get(),
            move || {
                app_window()
                    .id("nsh-detached-board")
                    .title("Workstation · 任务看板")
                    .default_size(size(px(1080.0), px(780.0)))
                    .open(true)
                    .on_open_change({
                        let s = st_b_sync.clone();
                        move |e| s.windows.board_window_open.set(e.open)
                    })
                    .content({
                        let st_bb = st_b_b.clone();
                        move || {
                            view()
                                .flex_1()
                                .bg(t::bg())
                                .p(px(14.0))
                                .child(super::board::board_view(st_bb.clone()))
                                .into_element()
                        }
                    })
                    .into_element()
            },
        ))
        .child(when(
            {
                let c = st_ws_c.clone();
                move || c.wf_studio.window_open.get()
            },
            {
                let c_sync = st_ws_sync.clone();
                let c_b = st_ws_b.clone();
                move || {
                    app_window()
                        .id("nsh-detached-studio")
                        .title("Workstation · 工作流编排工坊")
                        .default_size(size(px(1460.0), px(920.0)))
                        .open(true)
                        .on_open_change({
                            let s = c_sync.clone();
                            move |e| s.wf_studio.window_open.set(e.open)
                        })
                        .content({
                            let sb = c_b.clone();
                            move || {
                                let win_id = "studio-detached";
                                let st_esc = sb.clone();
                                on_key_with(
                                    "escape",
                                    KeyOptions {
                                        scope: KeyScope::Window,
                                        when: nsh_core::keymap::When::Always,
                                        ..Default::default()
                                    },
                                    move |_| {
                                        st_esc.studio_escape_action_in_window("studio-detached");
                                    },
                                );
                                register_studio_shortcuts(
                                    sb.clone(),
                                    "studio-detached",
                                    KeyScope::Window,
                                );

                                let sb_cap_c = sb.clone();
                                let sb_cap_n = sb.clone();
                                let sb_ok = sb.clone();
                                let sb_unavail = sb.clone();
                                let mut root = view()
                                    .test_id("studio-detached-window-root")
                                    .relative()
                                    .flex_1()
                                    .w_full()
                                    .h_full()
                                    .bg(t::bg())
                                    .child(when(
                                        move || {
                                            sb_cap_c.supports_feature(
                                                workstation_desktop_core::DesktopFeature::WorkflowStudio,
                                            )
                                        },
                                        move || {
                                            super::workflow_studio::studio_root_in_window(
                                                sb_ok.clone(),
                                                win_id,
                                            )
                                            .into_element()
                                        },
                                    ))
                                    .child(when(
                                        move || {
                                            !sb_cap_n.supports_feature(
                                                workstation_desktop_core::DesktopFeature::WorkflowStudio,
                                            )
                                        },
                                        move || {
                                            capability_unavailable_card(
                                                sb_unavail.clone(),
                                                workstation_desktop_core::DesktopFeature::WorkflowStudio,
                                            )
                                            .into_element()
                                        },
                                    ));
                                for m in super::studio_modals::studio_modals_for_window(
                                    sb.clone(),
                                    win_id,
                                ) {
                                    root = root.child(m);
                                }
                                root = root.child(toast_overlay(sb.clone()));
                                root.into_element()
                            }
                        })
                        .into_element()
                }
            },
        ))
        .into_element()
}

fn can_handle_studio_shortcut(st: &Store, window_id: &str) -> bool {
    let active = if window_id == "main" {
        st.nav.active_tab.get() == "workflow_studio"
    } else {
        st.wf_studio.window_open.get()
    };
    active && !st.studio_has_blocking_modal_in_window(window_id)
}

fn register_studio_shortcuts(st: Store, window_id: &'static str, scope: KeyScope) {
    let key_opts_ne = move || KeyOptions {
        scope,
        when: nsh_core::keymap::When::NotEditing,
        ..Default::default()
    };

    let st_k = st.clone();
    on_key_with("mod+z", key_opts_ne(), move |_| {
        if can_handle_studio_shortcut(&st_k, window_id) {
            st_k.studio_undo();
        }
    });
    let st_k = st.clone();
    on_key_with("mod+shift+z", key_opts_ne(), move |_| {
        if can_handle_studio_shortcut(&st_k, window_id) {
            st_k.studio_redo();
        }
    });
    let st_k = st.clone();
    on_key_with("backspace", key_opts_ne(), move |_| {
        if can_handle_studio_shortcut(&st_k, window_id) {
            st_k.studio_shortcut_delete_in_window(window_id);
        }
    });
    let st_k = st.clone();
    on_key_with("delete", key_opts_ne(), move |_| {
        if can_handle_studio_shortcut(&st_k, window_id) {
            st_k.studio_shortcut_delete_in_window(window_id);
        }
    });

    const PAN_STEP: f64 = 64.0;
    const PAN_FINE: f64 = 16.0;
    const NUDGE_FINE: f64 = 2.0;

    // Directional arrows: nudge selected node by GRID_SNAP, or pan viewport when no node selected.
    for (key, dx, dy) in [
        ("left", -1.0_f64, 0.0_f64),
        ("right", 1.0_f64, 0.0_f64),
        ("up", 0.0_f64, -1.0_f64),
        ("down", 0.0_f64, 1.0_f64),
    ] {
        let st_k = st.clone();
        on_key_with(key, key_opts_ne(), move |_| {
            if !can_handle_studio_shortcut(&st_k, window_id) {
                return;
            }
            if !st_k.wf_studio.selected_node.get().is_empty() {
                let step = crate::studio_model::GRID_SNAP;
                st_k.studio_nudge_selected_node(dx * step, dy * step, true);
            } else {
                st_k.studio_pan_by(-dx * PAN_STEP, -dy * PAN_STEP);
            }
        });
    }

    // Shift + arrows: fine nudge (unsnapped) when node selected, or fine pan otherwise.
    for (key, dx, dy) in [
        ("shift+left", -1.0_f64, 0.0_f64),
        ("shift+right", 1.0_f64, 0.0_f64),
        ("shift+up", 0.0_f64, -1.0_f64),
        ("shift+down", 0.0_f64, 1.0_f64),
    ] {
        let st_k = st.clone();
        on_key_with(key, key_opts_ne(), move |_| {
            if !can_handle_studio_shortcut(&st_k, window_id) {
                return;
            }
            if !st_k.wf_studio.selected_node.get().is_empty() {
                st_k.studio_nudge_selected_node(dx * NUDGE_FINE, dy * NUDGE_FINE, false);
            } else {
                st_k.studio_pan_by(-dx * PAN_FINE, -dy * PAN_FINE);
            }
        });
    }

    // Alt + arrows: always pan the viewport even while a node is selected.
    for (key, dx, dy) in [
        ("alt+left", -1.0_f64, 0.0_f64),
        ("alt+right", 1.0_f64, 0.0_f64),
        ("alt+up", 0.0_f64, -1.0_f64),
        ("alt+down", 0.0_f64, 1.0_f64),
    ] {
        let st_k = st.clone();
        on_key_with(key, key_opts_ne(), move |_| {
            if can_handle_studio_shortcut(&st_k, window_id) {
                st_k.studio_pan_by(-dx * PAN_STEP, -dy * PAN_STEP);
            }
        });
    }

    // Node cycling: '[' (previous) and ']' (next).
    let st_k = st.clone();
    on_key_with("[", key_opts_ne(), move |_| {
        if can_handle_studio_shortcut(&st_k, window_id) {
            st_k.studio_cycle_node(-1);
        }
    });
    let st_k = st.clone();
    on_key_with("]", key_opts_ne(), move |_| {
        if can_handle_studio_shortcut(&st_k, window_id) {
            st_k.studio_cycle_node(1);
        }
    });

    // Edge cycling: 'shift+[' (previous) and 'shift+]' (next).
    let st_k = st.clone();
    on_key_with("shift+[", key_opts_ne(), move |_| {
        if can_handle_studio_shortcut(&st_k, window_id) {
            st_k.studio_cycle_edge(-1);
        }
    });
    let st_k = st.clone();
    on_key_with("shift+]", key_opts_ne(), move |_| {
        if can_handle_studio_shortcut(&st_k, window_id) {
            st_k.studio_cycle_edge(1);
        }
    });

    // Zoom & fit shortcuts.
    for key in ["=", "mod+="] {
        let st_k = st.clone();
        on_key_with(key, key_opts_ne(), move |_| {
            if can_handle_studio_shortcut(&st_k, window_id) {
                st_k.studio_zoom_step(1.1);
            }
        });
    }
    for key in ["-", "mod+-"] {
        let st_k = st.clone();
        on_key_with(key, key_opts_ne(), move |_| {
            if can_handle_studio_shortcut(&st_k, window_id) {
                st_k.studio_zoom_step(0.9);
            }
        });
    }
    for key in ["0", "mod+0"] {
        let st_k = st.clone();
        on_key_with(key, key_opts_ne(), move |_| {
            if can_handle_studio_shortcut(&st_k, window_id) {
                st_k.studio_zoom_reset();
            }
        });
    }
    let st_k = st.clone();
    on_key_with("f", key_opts_ne(), move |_| {
        if can_handle_studio_shortcut(&st_k, window_id) {
            st_k.studio_fit_canvas();
        }
    });
}
