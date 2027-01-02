use crate::state::Store;
use crate::ui_kit as k;
use crate::ui_kit::card;
use crate::ui_kit::{Metric, Paint};
use nsh_core::prelude::*;

pub(super) fn disconnected_banner(st: Store) -> AnyElement {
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
                    .px(Metric::InsetSection.points())
                    .py(Metric::InsetRelaxed.points())
                    .bg(Paint::Error.color().opacity(0.11))
                    .border_b(Metric::StrokeOutline.points())
                    .border_color(Paint::Error.color().opacity(0.35))
                    .test_id("banner-disconnected")
                    .child(
                        view()
                            .w_full()
                            .flex_col()
                            .gap(k::Space::Sm.to_points())
                            .child(
                                view()
                                    .w_full()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(k::Space::Lg.to_points())
                                    .child(
                                        view()
                                            .flex_1()
                                            .flex_row()
                                            .items_center()
                                            .gap(k::Space::Md.to_points())
                                            .child(
                                                view()
                                                    .size(k::Space::Md.to_points())
                                                    .rounded_full()
                                                    .bg(Paint::Error.color())
                                                    .flex_none(),
                                            )
                                            .child(
                                                text(move || {
                                                    if st_title.conn_mode().get() == "wss" {
                                                        k::sh(crate::ui_copy::STATUS_REMOTE_DISCONNECTED)
                                                    } else {
                                                        k::sh(crate::ui_copy::STATUS_LOCAL_DISCONNECTED)
                                                    }
                                                })
                                                .text_size(Metric::TypeLabel.points())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(Paint::Error.color())
                                                .flex_none(),
                                            )
                                            .child(
                                                text(move || {
                                                    let mode_lbl = if st_ep.conn_mode().get() == "wss" {
                                                        "远程"
                                                    } else {
                                                        "本地"
                                                    };
                                                    k::sh(format!(
                                                        "{mode_lbl} · {}",
                                                        st_ep.conn_endpoint().get()
                                                    ))
                                                })
                                                .text_size(Metric::TypeSmall.points())
                                                .font_family("SF Mono, Menlo, monospace")
                                                .text_color(Paint::Secondary.color())
                                                .number_of_lines(1),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .flex_none()
                                            .flex_row()
                                            .items_center()
                                            .gap(k::Space::Sm.to_points())
                                            .child(when(
                                                move || st_local_btn_cond.conn_mode().get() != "wss",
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
                                                move || st_remote_btn_cond.conn_mode().get() == "wss",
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
                                    .gap(k::Space::Lg.to_points())
                                    .child(view().flex_1().child(when(
                                        move || !st_err_cond.last_conn_error().get().is_empty(),
                                        move || {
                                            let st_et = st_err_txt.clone();
                                            text(move || {
                                                k::sh(format!(
                                                    "错误详情：{}",
                                                    st_et.last_conn_error().get()
                                                ))
                                            })
                                            .text_size(Metric::TypeAnnotation.points())
                                            .text_color(Paint::Error.color())
                                            .test_id("banner-conn-error")
                                            .into_element()
                                        },
                                    )))
                                    .child(when(
                                        move || st_cmd_cond.conn_mode().get() != "wss",
                                        move || {
                                            let st_c = st_cmd_txt.clone();
                                            text(move || {
                                                let sock = st_c.local_socket_path();
                                                k::sh(format!(
                                                    "启动命令：workstation-server serve --socket {sock}"
                                                ))
                                            })
                                            .text_size(Metric::TypeTimestamp.points())
                                            .font_family("SF Mono, Menlo, monospace")
                                            .text_color(Paint::Hint.color())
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

pub(super) fn status_strip(st: Store) -> View {
    let st_txt = st.clone();
    let st_col_dot = st.clone();
    let st_col_txt = st.clone();
    let st_diag_cond = st.clone();
    let st_diag_body = st.clone();
    view()
        .w_full()
        .h(Metric::HeightStatusStrip.points())
        .flex_row()
        .items_center()
        .justify_between()
        .px(Metric::InsetSection.points())
        .bg(Paint::Sidebar.color())
        .border_t(Metric::StrokeOutline.points())
        .border_color(Paint::Divider.color())
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(Metric::InsetSection.points())
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(k::Space::Sm.to_points())
                        .child(
                            view()
                                .size(k::Space::Sm.to_points())
                                .rounded_full()
                                .bg(move || match st_col_dot.effective_connection_state() {
                                    workstation_desktop_core::ConnectionState::Connected => {
                                        Paint::Success.color()
                                    }
                                    workstation_desktop_core::ConnectionState::Connecting => {
                                        Paint::Warning.color()
                                    }
                                    workstation_desktop_core::ConnectionState::Disconnected => {
                                        Paint::Error.color()
                                    }
                                }),
                        )
                        .child(
                            text(move || {
                                let is_remote = st_txt.conn_mode().get() == "wss";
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
                            .text_size(Metric::TypeTimestamp.points())
                            .text_color(move || {
                                match st_col_txt.effective_connection_state() {
                                    workstation_desktop_core::ConnectionState::Connected => {
                                        Paint::Secondary.color()
                                    }
                                    workstation_desktop_core::ConnectionState::Connecting => {
                                        Paint::Warning.color()
                                    }
                                    workstation_desktop_core::ConnectionState::Disconnected => {
                                        Paint::Error.color()
                                    }
                                }
                            }),
                        ),
                )
                .child(k::text_label(
                    crate::ui_copy::STATUS_SHORTCUTS,
                    10.5,
                    Paint::Hint.color(),
                )),
        )
        .child(when(
            move || st_diag_cond.dev_diagnostics().get(),
            move || {
                let s = st_diag_body.clone();
                text(move || {
                    k::sh(format!(
                        "{} · {}",
                        s.conn_mode().get().to_uppercase(),
                        s.conn_endpoint().get()
                    ))
                })
                .text_size(Metric::TypeTimestamp.points())
                .font_family("SF Mono, Menlo, monospace")
                .text_color(Paint::Hint.color())
                .test_id("status-dev-endpoint")
                .into_element()
            },
        ))
}

pub(super) fn toast_overlay(st: Store) -> AnyElement {
    let st_cond = st.clone();
    let st_txt = st.clone();
    let st_close = st.clone();
    let st_col = st.clone();
    let st_tone = st.clone();
    let st_top = st.clone();
    k::live_region_for_tone(move || k::is_assertive_tone(&st_tone.notice_tone().get()))
        .absolute()
        .top(move || {
            if st_top.effective_connection_state()
                == workstation_desktop_core::ConnectionState::Disconnected
            {
                Metric::OffsetToastBanner.points()
            } else if matches!(st_top.effective_tab().as_str(), "workflow_studio" | "task") {
                Metric::OffsetToastStudio.points()
            } else {
                Metric::OffsetToastDefault.points()
            }
        })
        .right(k::Space::Xxl.to_points())
        .z_index(3000)
        .max_w(Metric::WidthToast.points())
        .test_id("toast-live-region")
        .child(when(
            move || st_cond.toast_visible().get(),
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
                    .max_w(Metric::WidthToast.points())
                    .test_id("toast-overlay")
                    .bind_motion(&m)
                    .child(
                        card()
                            .flex_row()
                            .items_center()
                            .gap(Metric::InsetField.points())
                            .px(Metric::InsetSection.points())
                            .py(Metric::InsetRelaxed.points())
                            .bg(Paint::Dialog.color())
                            .border_color(move || {
                                Paint::Status(&st_d.notice_tone().get())
                                    .color()
                                    .opacity(0.45)
                            })
                            .shadow_lg()
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .px(Metric::InsetRowPlus.points())
                                    .py(k::Space::Xxs.to_points())
                                    .rounded_full()
                                    .bg(move || {
                                        Paint::StatusSurface(&st_badge_bg.notice_tone().get())
                                            .color()
                                    })
                                    .border(Metric::StrokeOutline.points())
                                    .border_color(move || {
                                        Paint::Status(&st_badge_bd.notice_tone().get())
                                            .color()
                                            .opacity(0.28)
                                    })
                                    .flex_none()
                                    .child(
                                        text(move || {
                                            k::sh(k::notice_tone_prefix(
                                                &st_badge_txt.notice_tone().get(),
                                            ))
                                        })
                                        .text_size(Metric::TypeTimestamp.points())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || {
                                            Paint::Status(&st_badge_col.notice_tone().get()).color()
                                        })
                                        .number_of_lines(1),
                                    ),
                            )
                            .child(
                                text(move || k::sh(st_t.notice().get()))
                                    .text_size(Metric::TypeLabel.points())
                                    .text_color(Paint::Body.color())
                                    .max_w(Metric::WidthToastBody.points()),
                            )
                            .child(k::icon_button(
                                Some(
                                    k::icon_glyph("×", Paint::Secondary.color(), 12.5)
                                        .into_element(),
                                ),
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
