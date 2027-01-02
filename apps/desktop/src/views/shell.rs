use crate::state::Store;
use crate::theme as t;
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_core::element::desktop::window as app_window;
use nsh_core::prelude::*;

fn shell_modal_state(st: &Store) -> crate::store_logic::ShellModalState {
    crate::store_logic::ShellModalState {
        cancel_modal_open: st.cancel_modal_open.get(),
        shortcuts_modal_open: st.shortcuts_modal_open.get(),
        theme_modal_open: st.theme_modal_open.get(),
        omni_open: st.omni_open.get(),
        composer_open: st.composer_open.get(),
        step_up_open: st.step_up_open.get(),
        mr_draft_open: st.mr_draft_open.get(),
        shot_zoom_open: st.shot_zoom_open.get(),
        wf_node_modal_open: st.wf_node_modal_open.get(),
        wf_remove_open: st.wf_remove_open.get(),
        rewind_modal_open: st.rewind_modal_open.get(),
        diff_discard_open: !st.diff_discard_target.get().is_empty(),
        workflow_studio_active: st.active_tab.get() == "workflow_studio",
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
                st_enter.omni_open.get() && st_enter.omni_dispatch_mode.get(),
                st_enter.composer_open.get(),
                &st_enter.active_tab.get(),
                !st_enter.selected_id.get().is_empty(),
            );
            match action {
                EnterAction::OmniLaunch => st_enter.launch_omni(),
                EnterAction::ComposerLaunch => st_enter.launch_from_composer(),
                EnterAction::SteerSubmit => {
                    let other_modal_open = shell_modal_state(&st_enter).has_blocking_modal();
                    if !other_modal_open && !st_enter.steer_text.get().trim().is_empty() {
                        st_enter.submit_steer();
                    }
                }
                EnterAction::None => {}
            }
        },
    );

    on_key("mod+k", move |_| {
        if st_k.omni_open.get() {
            st_k.close_omni_palette();
        } else {
            st_k.open_omni_palette();
        }
    });
    on_key("mod+b", move |_| {
        let open = !st_b.sidebar_open.get();
        st_b.sidebar_open.set(open);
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
                EscapeAction::CloseThemeModal => st_esc.theme_modal_open.set(false),
                EscapeAction::CloseOmni => {
                    if st_esc.omni_dispatch_mode.get() {
                        st_esc.exit_omni_dispatch_mode();
                    } else {
                        st_esc.close_omni_palette();
                    }
                }
                EscapeAction::CloseComposer => st_esc.close_composer(),
                EscapeAction::CloseStepUp => st_esc.step_up_open.set(false),
                EscapeAction::CloseMrDraft => st_esc.close_draft_pr_modal(),
                EscapeAction::CloseShotZoom => st_esc.shot_zoom_open.set(false),
                EscapeAction::CloseWfNodeModal => st_esc.wf_node_modal_open.set(false),
                EscapeAction::CancelWfRemove => st_esc.cancel_wf_remove(),
                EscapeAction::CancelRewind => st_esc.cancel_rewind(),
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
                    !st_d.selected_id.get().is_empty(),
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
                        st_sb_cond.sidebar_open.get()
                            && st_sb_cond.active_tab.get() != "workflow_studio"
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
                view()
                    .flex_1()
                    .h_full()
                    .p(px(14.0))
                    .child(super::mr_code::mr_view(st_mr.clone()))
                    .into_element()
            },
        ))
        .child(when(
            move || st_code_c.effective_tab() == "code",
            move || {
                view()
                    .flex_1()
                    .h_full()
                    .p(px(14.0))
                    .child(super::mr_code::code_view(st_code.clone()))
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
            move || super::workflow_studio::studio_root(st_studio_b.clone()).into_element(),
        ))
        .into_element()
}

fn disconnected_banner(st: Store) -> AnyElement {
    let st_cond = st.clone();
    let st_body = st.clone();
    k::live_alert()
        .w_full()
        .flex_none()
        .test_id("banner-disconnected-live")
        .child(when(
            move || !st_cond.connected.get(),
            move || {
                let st_ep = st_body.clone();
                let st_err_cond = st_body.clone();
                let st_err_txt = st_body.clone();
                let st_cmd_txt = st_body.clone();
                let st_copy = st_body.clone();
                let st_retry = st_body.clone();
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
                                                text("未连接到 workstation-server")
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t::bad())
                                                    .flex_none(),
                                            )
                                            .child(
                                                text(move || {
                                                    k::sh(format!(
                                                        "{} · {}",
                                                        st_ep.conn_mode.get().to_uppercase(),
                                                        st_ep.conn_endpoint.get()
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
                                            .child(k::btn_small(
                                                "复制启动命令",
                                                k::BtnKind::Secondary,
                                                "btn-banner-copy-cmd",
                                                move || {
                                                    let sock = st_copy.local_socket_path();
                                                    let cmd = format!(
                                                        "workstation-server serve --socket {sock}"
                                                    );
                                                    spawn(async move {
                                                        let _ = set_clipboard_text(cmd).await;
                                                    });
                                                    st_copy.set_notice(
                                                    "已复制 workstation-server 启动命令到剪贴板",
                                                    "ok",
                                                );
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
                                                    st_settings.set_tab("settings");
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
                                        move || !st_err_cond.last_conn_error.get().is_empty(),
                                        move || {
                                            let st_et = st_err_txt.clone();
                                            text(move || {
                                                k::sh(format!(
                                                    "错误详情：{}",
                                                    st_et.last_conn_error.get()
                                                ))
                                            })
                                            .text_size(px(11.2))
                                            .text_color(t::bad())
                                            .test_id("banner-conn-error")
                                            .into_element()
                                        },
                                    )))
                                    .child(
                                        text(move || {
                                            let sock = st_cmd_txt.local_socket_path();
                                            k::sh(format!(
                                                "启动命令：workstation-server serve --socket {sock}"
                                            ))
                                        })
                                        .text_size(px(10.8))
                                        .font_family("SF Mono, Menlo, monospace")
                                        .text_color(t::text_muted())
                                        .flex_none(),
                                    ),
                            ),
                    )
                    .into_element()
            },
        ))
        .into_element()
}

fn status_strip(st: Store) -> View {
    let st_txt = st.clone();
    let st_col = st.clone();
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
                            if st_col.connected.get() {
                                t::ok()
                            } else {
                                t::warn()
                            }
                        }))
                        .child(
                            text(move || {
                                if st_txt.connected.get() {
                                    if st_txt.conn_mode.get() == "wss" {
                                        k::sh(crate::ui_copy::STATUS_REMOTE_CONNECTED)
                                    } else {
                                        k::sh(crate::ui_copy::STATUS_LOCAL_CONNECTED)
                                    }
                                } else {
                                    k::sh(crate::ui_copy::STATUS_CONNECTING)
                                }
                            })
                            .text_size(px(10.8))
                            .text_color(move || {
                                if st_col.connected.get() {
                                    t::text_sec()
                                } else {
                                    t::warn()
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
            move || st_diag_cond.dev_diagnostics.get(),
            move || {
                let s = st_diag_body.clone();
                text(move || {
                    k::sh(format!(
                        "{} · {}",
                        s.conn_mode.get().to_uppercase(),
                        s.conn_endpoint.get()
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
    k::live_region_for_tone(move || k::is_assertive_tone(&st_tone.notice_tone.get()))
        .absolute()
        .top(move || {
            if !st_top.connected.get() {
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
            move || st_cond.toast_visible.get(),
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
                                t::tone_color(&st_d.notice_tone.get()).opacity(0.45)
                            })
                            .shadow_lg()
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded_full()
                                    .bg(move || t::tone_bg(&st_badge_bg.notice_tone.get()))
                                    .border(px(1.0))
                                    .border_color(move || {
                                        t::tone_color(&st_badge_bd.notice_tone.get()).opacity(0.28)
                                    })
                                    .flex_none()
                                    .child(
                                        text(move || {
                                            k::sh(k::notice_tone_prefix(
                                                &st_badge_txt.notice_tone.get(),
                                            ))
                                        })
                                        .text_size(px(10.8))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || {
                                            t::tone_color(&st_badge_col.notice_tone.get())
                                        })
                                        .number_of_lines(1),
                                    ),
                            )
                            .child(
                                text(move || k::sh(st_t.notice.get()))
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
            move || st_d_c.diff_window_open.get(),
            move || {
                app_window()
                    .id("nsh-detached-diff")
                    .title("Workstation · 独立 Diff 审阅")
                    .default_size(size(px(1240.0), px(840.0)))
                    .open(true)
                    .on_open_change({
                        let s = st_d_sync.clone();
                        move |e| s.diff_window_open.set(e.open)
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
                                    st_s.diff_files,
                                    st_s.diff_patch,
                                    st_s.diff_summary,
                                    st_s.diff_sel,
                                    st_s.diff_all_files,
                                    st_s.diff_layout,
                                    st_s.diff_loading,
                                    st_s.diff_error,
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
            move || st_t_c.term_window_open.get(),
            move || {
                app_window()
                    .id("nsh-detached-term")
                    .title("Workstation · 交互式终端")
                    .default_size(size(px(1000.0), px(680.0)))
                    .open(true)
                    .on_open_change({
                        let s = st_t_sync.clone();
                        move |e| s.term_window_open.set(e.open)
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
            move || st_b_c.board_window_open.get(),
            move || {
                app_window()
                    .id("nsh-detached-board")
                    .title("Workstation · 任务看板")
                    .default_size(size(px(1080.0), px(780.0)))
                    .open(true)
                    .on_open_change({
                        let s = st_b_sync.clone();
                        move |e| s.board_window_open.set(e.open)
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

                                let mut root = view()
                                    .test_id("studio-detached-window-root")
                                    .relative()
                                    .flex_1()
                                    .w_full()
                                    .h_full()
                                    .bg(t::bg())
                                    .child(super::workflow_studio::studio_root_in_window(
                                        sb.clone(),
                                        win_id,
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
        st.active_tab.get() == "workflow_studio"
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
