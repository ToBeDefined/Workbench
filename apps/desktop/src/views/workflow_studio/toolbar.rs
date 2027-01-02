use crate::state::Store;
use crate::theme as t;
use crate::ui_kit as k;
use nsh_core::AccessibilityState;
use nsh_core::prelude::*;

pub(super) fn studio_toolbar_in_window(st: Store, window_id: &str) -> View {
    let win_id = window_id.to_string();
    let sw = st.wf_studio.clone();

    let preflight_label = {
        let s = sw.clone();
        move || {
            let v = s.validation.get();
            if !v.ok {
                format!("预检 · {} 错误", v.errors.len())
            } else if !v.warnings.is_empty() {
                format!("预检 · {} 警告", v.warnings.len())
            } else {
                "预检通过".to_string()
            }
        }
    };

    let row_primary = view()
        .w_full()
        .h(px(46.0))
        .flex_none()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(12.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    k::btn_small("← 任务", k::BtnKind::Ghost, "btn-studio-back-tasks", {
                        let c = st.clone();
                        move || c.set_tab("task")
                    })
                    .flex_none(),
                )
                .child(view().flex_none().child(k::select_pills(
                    &[("template", "模板工坊"), ("instance", "实例编排")],
                    sw.mode.read_only(),
                    {
                        let c = st.clone();
                        move |v| c.studio_request_switch_mode(&v)
                    },
                    "studio-mode-",
                )))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .flex_col()
                        .gap(px(1.5))
                        .child(
                            text({
                                let s = sw.clone();
                                move || {
                                    if s.mode.get() == "instance" {
                                        let t = s.instance_task_title.get();
                                        if t.is_empty() {
                                            k::sh("未选择实例任务")
                                        } else {
                                            k::sh(t)
                                        }
                                    } else {
                                        let n = s.current_tpl_name.get();
                                        if n.trim().is_empty() {
                                            k::sh("未命名工作流模板")
                                        } else {
                                            k::sh(n)
                                        }
                                    }
                                }
                            })
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t::text())
                            .truncate()
                            .whitespace_nowrap()
                            .number_of_lines(1),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .overflow_hidden()
                                .child(
                                    text({
                                        let s = sw.clone();
                                        move || {
                                            if s.mode.get() == "instance" {
                                                k::sh(format!(
                                                    "图 v{} · {}",
                                                    s.base_graph_version.get(),
                                                    if s.instance_task_id.get().is_empty() {
                                                        "未加载"
                                                    } else {
                                                        "在线实例"
                                                    }
                                                ))
                                            } else if s.current_tpl_builtin.get() {
                                                k::sh("内置模板基准（只读）")
                                            } else if s.current_tpl_id.get().is_empty() {
                                                k::sh("未保存的新蓝图")
                                            } else if s.current_tpl_head_version.get() > 0 {
                                                k::sh(format!(
                                                    "已发布 v{}",
                                                    s.current_tpl_head_version.get()
                                                ))
                                            } else {
                                                k::sh("草稿模板（未发布）")
                                            }
                                        }
                                    })
                                    .text_size(px(10.5))
                                    .text_color(t::text_muted())
                                    .number_of_lines(1),
                                )
                                .child(
                                    text({
                                        let s = sw.clone();
                                        move || {
                                            if s.graph_dirty.get() || s.draft_dirty.get() {
                                                k::sh(if s.mode.get() == "instance" {
                                                    "● 未应用更改"
                                                } else {
                                                    "● 未发布更改"
                                                })
                                            } else {
                                                k::sh("")
                                            }
                                        }
                                    })
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t::warn())
                                    .number_of_lines(1),
                                ),
                        ),
                ),
        )
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(when(
                    {
                        let sig = sw.mode;
                        move || sig.get() == "template"
                    },
                    {
                        let cb_st = st.clone();
                        let win_id_t = win_id.clone();
                        move || {
                            let c = cb_st.clone();
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(k::btn_small(
                                    "保存草稿",
                                    k::BtnKind::Secondary,
                                    "btn-studio-save-draft",
                                    {
                                        let a = c.clone();
                                        let w = win_id_t.clone();
                                        move || {
                                            a.studio_set_window_hint(&w);
                                            a.studio_request_save_draft_or_save_as()
                                        }
                                    },
                                ))
                                .child(k::btn_small(
                                    "发布 / 另存模板",
                                    k::BtnKind::Primary,
                                    "btn-studio-publish",
                                    {
                                        let a = c.clone();
                                        let w = win_id_t.clone();
                                        move || {
                                            a.studio_set_window_hint(&w);
                                            a.studio_request_publish()
                                        }
                                    },
                                ))
                                .child(k::btn_small(
                                    "以此图新建任务",
                                    k::BtnKind::Secondary,
                                    "btn-studio-open-launch",
                                    {
                                        let a = c.clone();
                                        let w = win_id_t.clone();
                                        move || {
                                            a.studio_set_window_hint(&w);
                                            a.studio_open_launch_modal()
                                        }
                                    },
                                ))
                                .into_element()
                        }
                    },
                ))
                .child(when(
                    {
                        let sig = sw.mode;
                        move || sig.get() == "instance"
                    },
                    {
                        let cb_st = st.clone();
                        let win_id_i = win_id.clone();
                        move || {
                            let c = cb_st.clone();
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    k::btn_small(
                                        "放弃更改",
                                        k::BtnKind::Ghost,
                                        "btn-studio-discard-edits",
                                        {
                                            let a = c.clone();
                                            move || {
                                                if a.wf_studio.graph_dirty.get()
                                                    || a.wf_studio.draft_dirty.get()
                                                {
                                                    a.studio_request_discard_local_edits();
                                                }
                                            }
                                        },
                                    )
                                    .disabled({
                                        let s = c.wf_studio.clone();
                                        move || !s.graph_dirty.get() && !s.draft_dirty.get()
                                    })
                                    .opacity({
                                        let s = c.wf_studio.clone();
                                        move || {
                                            if s.graph_dirty.get() || s.draft_dirty.get() {
                                                1.0_f32
                                            } else {
                                                0.45_f32
                                            }
                                        }
                                    })
                                    .accessibility_state({
                                        let s = c.wf_studio.clone();
                                        move || AccessibilityState {
                                            disabled: !s.graph_dirty.get() && !s.draft_dirty.get(),
                                            ..Default::default()
                                        }
                                    }),
                                )
                                .child(k::btn_small(
                                    "仅保存图",
                                    k::BtnKind::Secondary,
                                    "btn-studio-apply-save",
                                    {
                                        let a = c.clone();
                                        let w = win_id_i.clone();
                                        move || {
                                            a.studio_set_window_hint(&w);
                                            a.studio_request_apply_instance(false)
                                        }
                                    },
                                ))
                                .child(k::btn_small(
                                    "保存并运行",
                                    k::BtnKind::Primary,
                                    "btn-studio-apply-run",
                                    {
                                        let a = c.clone();
                                        let w = win_id_i.clone();
                                        move || {
                                            a.studio_set_window_hint(&w);
                                            a.studio_request_apply_instance(true)
                                        }
                                    },
                                ))
                                .child(k::btn_small(
                                    "新建任务",
                                    k::BtnKind::Secondary,
                                    "btn-studio-inst-launch",
                                    {
                                        let a = c.clone();
                                        let w = win_id_i.clone();
                                        move || {
                                            a.studio_set_window_hint(&w);
                                            a.studio_open_launch_modal()
                                        }
                                    },
                                ))
                                .into_element()
                        }
                    },
                )),
        );

    let row_tools = view()
        .w_full()
        .h(px(40.0))
        .flex_none()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(12.0))
        .border_t(px(1.0))
        .border_color(t::hairline())
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    k::icon_button(
                        Some(k::icon_glyph("↶", t::text_sec(), 12.0).into_element()),
                        "撤销",
                        "撤销画布编辑",
                        k::BtnKind::Ghost,
                        "btn-studio-undo",
                        {
                            let c = st.clone();
                            move || {
                                if c.studio_can_undo() {
                                    c.studio_undo();
                                }
                            }
                        },
                    )
                    .disabled({
                        let c = st.clone();
                        let ep = sw.undo_epoch;
                        move || {
                            let _ = ep.get();
                            !c.studio_can_undo()
                        }
                    })
                    .opacity({
                        let c = st.clone();
                        let ep = sw.undo_epoch;
                        move || {
                            let _ = ep.get();
                            if c.studio_can_undo() {
                                1.0_f32
                            } else {
                                0.45_f32
                            }
                        }
                    })
                    .accessibility_state({
                        let c = st.clone();
                        let ep = sw.undo_epoch;
                        move || {
                            let _ = ep.get();
                            AccessibilityState {
                                disabled: !c.studio_can_undo(),
                                ..Default::default()
                            }
                        }
                    }),
                )
                .child(
                    k::icon_button(
                        Some(k::icon_glyph("↷", t::text_sec(), 12.0).into_element()),
                        "重做",
                        "重做画布编辑",
                        k::BtnKind::Ghost,
                        "btn-studio-redo",
                        {
                            let c = st.clone();
                            move || {
                                if c.studio_can_redo() {
                                    c.studio_redo();
                                }
                            }
                        },
                    )
                    .disabled({
                        let c = st.clone();
                        let ep = sw.undo_epoch;
                        move || {
                            let _ = ep.get();
                            !c.studio_can_redo()
                        }
                    })
                    .opacity({
                        let c = st.clone();
                        let ep = sw.undo_epoch;
                        move || {
                            let _ = ep.get();
                            if c.studio_can_redo() {
                                1.0_f32
                            } else {
                                0.45_f32
                            }
                        }
                    })
                    .accessibility_state({
                        let c = st.clone();
                        let ep = sw.undo_epoch;
                        move || {
                            let _ = ep.get();
                            AccessibilityState {
                                disabled: !c.studio_can_redo(),
                                ..Default::default()
                            }
                        }
                    }),
                )
                .child(k::btn_small(
                    "自动排版",
                    k::BtnKind::Secondary,
                    "btn-studio-auto-layout",
                    {
                        let c = st.clone();
                        move || c.studio_auto_layout_nodes()
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(1.0))
                        .p(px(2.0))
                        .rounded(px(9.0))
                        .bg(t::track_bg())
                        .border(px(1.0))
                        .border_color(t::hairline())
                        .child(
                            k::icon_button(
                                Some(k::icon_glyph("-", t::text_sec(), 12.5).into_element()),
                                "",
                                "缩小画布",
                                k::BtnKind::Ghost,
                                "btn-studio-zoom-out",
                                {
                                    let c = st.clone();
                                    move || c.studio_zoom_step(0.9)
                                },
                            )
                            .px(px(7.0))
                            .py(px(4.0)),
                        )
                        .child(
                            k::interactive_row("btn-studio-zoom-reset", {
                                let c = st.clone();
                                move || c.studio_zoom_reset()
                            })
                            .accessibility_label({
                                let sig = sw.viewport;
                                move || {
                                    Some(k::sh(format!(
                                        "重置画布缩放，当前 {}%",
                                        (sig.get().zoom * 100.0).round() as i32
                                    )))
                                }
                            })
                            .px(px(6.0))
                            .child(
                                text({
                                    let sig = sw.viewport;
                                    move || {
                                        k::sh(format!(
                                            "{}%",
                                            (sig.get().zoom * 100.0).round() as i32
                                        ))
                                    }
                                })
                                .text_size(px(11.0))
                                .font_family("SF Mono, Menlo, monospace")
                                .text_color(t::text_sec()),
                            ),
                        )
                        .child(
                            k::icon_button(
                                Some(k::icon_glyph("+", t::text_sec(), 12.5).into_element()),
                                "",
                                "放大画布",
                                k::BtnKind::Ghost,
                                "btn-studio-zoom-in",
                                {
                                    let c = st.clone();
                                    move || c.studio_zoom_step(1.1)
                                },
                            )
                            .px(px(7.0))
                            .py(px(4.0)),
                        )
                        .child(k::btn_small(
                            "适应",
                            k::BtnKind::Ghost,
                            "btn-studio-fit",
                            {
                                let c = st.clone();
                                move || c.studio_fit_canvas()
                            },
                        )),
                ),
        )
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(k::btn_small_dyn(
                    preflight_label,
                    k::BtnKind::Secondary,
                    "btn-studio-preflight-jump",
                    {
                        let c = st.clone();
                        move || c.studio_select_right_tab("check")
                    },
                ))
                .child(k::btn_small(
                    "历史",
                    k::BtnKind::Secondary,
                    "btn-studio-history-tab",
                    {
                        let c = st.clone();
                        move || c.studio_select_right_tab("history")
                    },
                ))
                .child(k::btn_small(
                    "独立窗口",
                    k::BtnKind::Ghost,
                    "btn-studio-detach-window",
                    {
                        let c = st.clone();
                        move || c.studio_toggle_window_open()
                    },
                )),
        );

    view()
        .w_full()
        .h(px(87.0))
        .flex_none()
        .flex_col()
        .bg(t::bg_side())
        .border_b(px(1.0))
        .border_color(t::hairline())
        .child(row_primary)
        .child(row_tools)
}

pub(super) fn studio_banner(st: Store, window_id: &str) -> View {
    let banner_sig = st.wf_studio.banner;
    let st_close = st.clone();
    let st_rebase = st.clone();
    let win_rb = window_id.to_string();
    view()
        .w_full()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(14.0))
        .py(px(8.0))
        .bg(t::warn().opacity(0.12))
        .border_b(px(1.0))
        .border_color(t::warn().opacity(0.35))
        .child(
            view().flex_1().child(
                text(move || k::sh(banner_sig.get()))
                    .text_size(px(11.5))
                    .text_color(t::text())
                    .number_of_lines(3),
            ),
        )
        .child(when(
            {
                let k_sig = st.wf_studio.banner_kind;
                move || {
                    let k = k_sig.get();
                    k == "instance_conflict" || k == "instance_remote_ahead"
                }
            },
            move || {
                k::btn_small(
                    "三方合并线上新版本",
                    k::BtnKind::Secondary,
                    "btn-studio-rebase-server",
                    {
                        let a = st_rebase.clone();
                        let w = win_rb.clone();
                        move || a.studio_rebase_to_latest_server_in_window(&w)
                    },
                )
                .into_element()
            },
        ))
        .child(when(
            {
                let k_sig = st.wf_studio.banner_kind;
                move || k_sig.get() == "draft_conflict"
            },
            {
                let c = st.clone();
                move || {
                    k::btn_small(
                        "强制覆盖草稿",
                        k::BtnKind::Secondary,
                        "btn-studio-force-draft",
                        {
                            let a = c.clone();
                            move || a.studio_force_save_draft()
                        },
                    )
                    .into_element()
                }
            },
        ))
        .child(when(
            {
                let s = st.wf_studio.clone();
                move || s.banner_kind.get() == "template_head_conflict"
            },
            {
                move || {
                    view()
                        .flex_row()
                        .gap(px(6.0))
                        .child(k::btn_small(
                            "同步版本号",
                            k::BtnKind::Secondary,
                            "btn-studio-sync-head",
                            {
                                let a = st.clone();
                                move || a.studio_refresh_head_version_only()
                            },
                        ))
                        .into_element()
                }
            },
        ))
        .child(k::btn_small(
            "知道了",
            k::BtnKind::Ghost,
            "btn-studio-banner-close",
            move || st_close.studio_dismiss_banner(),
        ))
}
