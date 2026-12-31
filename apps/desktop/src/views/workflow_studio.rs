use crate::state::Store;
use crate::studio_model as m;
use crate::theme as t;
use crate::types::{WorkflowTemplateSummary, status_tone};
use crate::ui_kit as k;
use nsh_core::prelude::*;
use serde_json::Value;

pub(crate) fn dyn_btn(
    label: impl IntoReactive<SharedString>,
    kind: k::BtnKind,
    test_id: &str,
    on_press: impl Fn() + 'static,
) -> View {
    let base_bg = match kind {
        k::BtnKind::Primary => t::accent(),
        k::BtnKind::Secondary => t::btn_sec(),
        k::BtnKind::Ghost => t::hover_tint(0.0),
        k::BtnKind::Danger => t::bad().opacity(0.10),
        k::BtnKind::Ok => t::ok().opacity(0.12),
    };
    let hover_bg = match kind {
        k::BtnKind::Primary => t::accent_hover(),
        k::BtnKind::Secondary => t::btn_sec_hover(),
        k::BtnKind::Ghost => t::hover_tint(0.065),
        k::BtnKind::Danger => t::bad().opacity(0.19),
        k::BtnKind::Ok => t::ok().opacity(0.20),
    };
    let fg = match kind {
        k::BtnKind::Primary => t::accent_ink(),
        k::BtnKind::Secondary => t::text(),
        k::BtnKind::Ghost => t::text_sec(),
        k::BtnKind::Danger => t::tone_color("bad"),
        k::BtnKind::Ok => t::tone_color("ok"),
    };
    let bd = match kind {
        k::BtnKind::Primary => t::primary_border(),
        k::BtnKind::Secondary => t::border(),
        k::BtnKind::Ghost => t::hover_tint(0.0),
        k::BtnKind::Danger => t::bad().opacity(0.25),
        k::BtnKind::Ok => t::ok().opacity(0.28),
    };
    view()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .px(px(10.0))
        .py(px(5.5))
        .rounded(px(8.5))
        .border_curve(BorderCurve::Continuous)
        .bg(base_bg)
        .border(px(1.0))
        .border_color(bd)
        .cursor_pointer()
        .transition_all()
        .duration(150.0)
        .hover(move |s| s.bg(hover_bg))
        .active(|s| s.scale(0.98))
        .on_press(move || on_press())
        .test_id_if(test_id)
        .child(
            text(label)
                .text_size(px(11.5))
                .font_weight(if matches!(kind, k::BtnKind::Primary) {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(fg)
                .number_of_lines(1),
        )
}

pub(crate) trait TestIdOpt: Sized {
    fn test_id_if(self, id: &str) -> Self;
}

impl TestIdOpt for View {
    fn test_id_if(self, id: &str) -> Self {
        if id.is_empty() {
            self
        } else {
            self.test_id(id)
        }
    }
}

pub(crate) fn studio_input(
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    height: f32,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    nsh_base::input()
        .value(value)
        .placeholder(placeholder.to_string())
        .on_change(move |s: &str| on_change(s))
        .multiline(multiline)
        .w_full()
        .h(px(height))
        .px(px(10.0))
        .py(px(7.0))
        .bg(t::well())
        .text_color(t::text())
        .placeholder_color(t::hsla(t::current().text_muted))
        .caret_color(t::hsla(t::current().accent))
        .selection_color(t::hsla_op(t::current().accent, 0.28))
        .text_size(px(12.2))
        .rounded(px(8.0))
        .border(px(1.0))
        .border_color(t::border())
        .transition_all()
        .duration(140.0)
        .focus(|s| {
            s.border_color(t::accent())
                .ring(px(2.0))
                .ring_color(t::accent().opacity(0.2))
        })
        .test_id(test_id)
}

pub(crate) fn field_label(s: &str) -> Text {
    text(s.to_string())
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t::text_sec())
}

pub(crate) fn section_title(s: &str) -> Text {
    text(s.to_string())
        .text_size(px(12.2))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t::text())
}

pub(crate) fn format_min_sec(sec: u64) -> String {
    if sec >= 3600 {
        format!("{:.1}h", sec as f64 / 3600.0)
    } else if sec >= 60 {
        format!("{}m", sec / 60)
    } else {
        format!("{}s", sec)
    }
}

pub fn studio_root(st: Store) -> AnyElement {
    studio_root_in_window(st, "main")
}

pub fn studio_root_in_window(st: Store, window_id: &str) -> AnyElement {
    let win_banner = window_id.to_string();
    view()
        .flex_1()
        .w_full()
        .h_full()
        .flex_col()
        .bg(t::bg())
        .child(studio_toolbar_in_window(st.clone(), window_id))
        .child(when(
            {
                let sig = st.wf_studio.banner;
                move || !sig.get().is_empty()
            },
            {
                let c = st.clone();
                move || studio_banner(c.clone(), &win_banner).into_element()
            },
        ))
        .child(
            view()
                .flex_1()
                .w_full()
                .flex_row()
                .overflow_hidden()
                .child(left_panel(st.clone(), window_id))
                .child(canvas_area(st.clone()))
                .child(right_inspector(st.clone(), window_id)),
        )
        .into_element()
}

fn studio_toolbar_in_window(st: Store, window_id: &str) -> View {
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

    view()
        .w_full()
        .h(px(58.0))
        .flex_none()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(14.0))
        .bg(t::bg_side())
        .border_b(px(1.0))
        .border_color(t::hairline())
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(k::btn_small(
                    "← 任务",
                    k::BtnKind::Ghost,
                    "btn-studio-back-tasks",
                    {
                        let c = st.clone();
                        move || c.set_tab("task")
                    },
                ))
                .child(k::select_pills(
                    &[("template", "模板工坊"), ("instance", "实例编排")],
                    sw.mode,
                    {
                        let c = st.clone();
                        move |v| c.studio_request_switch_mode(&v)
                    },
                    "studio-mode-",
                ))
                .child(
                    view()
                        .flex_col()
                        .gap(px(2.0))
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
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t::text())
                            .max_w(px(220.0))
                            .number_of_lines(1),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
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
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(k::btn_small("↶", k::BtnKind::Ghost, "btn-studio-undo", {
                    let c = st.clone();
                    move || c.studio_undo()
                }))
                .child(k::btn_small("↷", k::BtnKind::Ghost, "btn-studio-redo", {
                    let c = st.clone();
                    move || c.studio_redo()
                }))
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
                        .child(dyn_btn("-", k::BtnKind::Ghost, "btn-studio-zoom-out", {
                            let c = st.clone();
                            move || c.studio_zoom_step(0.9)
                        }))
                        .child(
                            view()
                                .px(px(6.0))
                                .cursor_pointer()
                                .test_id("btn-studio-zoom-reset")
                                .on_press({
                                    let c = st.clone();
                                    move || c.studio_zoom_reset()
                                })
                                .child(
                                    text({
                                        let sig = sw.zoom;
                                        move || {
                                            k::sh(format!(
                                                "{}%",
                                                (sig.get() * 100.0).round() as i32
                                            ))
                                        }
                                    })
                                    .text_size(px(11.0))
                                    .font_family("SF Mono, Menlo, monospace")
                                    .text_color(t::text_sec()),
                                ),
                        )
                        .child(dyn_btn("+", k::BtnKind::Ghost, "btn-studio-zoom-in", {
                            let c = st.clone();
                            move || c.studio_zoom_step(1.1)
                        }))
                        .child(dyn_btn("适应", k::BtnKind::Ghost, "btn-studio-fit", {
                            let c = st.clone();
                            move || c.studio_fit_canvas()
                        })),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(dyn_btn(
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
                ))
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
                                .child(k::btn_small(
                                    "放弃更改",
                                    k::BtnKind::Ghost,
                                    "btn-studio-discard-edits",
                                    {
                                        let a = c.clone();
                                        move || a.studio_request_discard_local_edits()
                                    },
                                ))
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
        )
}

fn studio_banner(st: Store, window_id: &str) -> View {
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

fn category_zh(cat: &str) -> &'static str {
    match cat {
        "delivery" => "交付",
        "ios" => "iOS",
        "android" => "Android",
        "fullstack" => "多仓",
        "review" => "审查",
        "custom" => "自定义",
        _ => "通用",
    }
}

fn left_panel(st: Store, window_id: &str) -> View {
    let quick_btn = |label: &str, kind: &str, tid: &str, stc: Store| -> View {
        let k_s = kind.to_string();
        dyn_btn(label.to_string(), k::BtnKind::Secondary, tid, move || {
            stc.studio_add_node_of_kind(&k_s)
        })
    };

    view()
        .w(px(252.0))
        .min_w(px(252.0))
        .h_full()
        .flex_col()
        .bg(t::bg_side())
        .border_r(px(1.0))
        .border_color(t::hairline())
        .child(
            view()
                .p(px(11.0))
                .pb(px(8.0))
                .flex_col()
                .gap(px(7.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::heading("快速添加节点", 12.0))
                        .child(k::kbd_hint("连线编排")),
                )
                .child(
                    view()
                        .flex_row()
                        .gap(px(6.0))
                        .child(view().flex_1().child(quick_btn(
                            "+ 智能体",
                            "agent",
                            "studio-add-agent",
                            st.clone(),
                        )))
                        .child(view().flex_1().child(quick_btn(
                            "+ 命令验证",
                            "command",
                            "studio-add-command",
                            st.clone(),
                        ))),
                )
                .child(
                    view()
                        .flex_row()
                        .gap(px(6.0))
                        .child(view().flex_1().child(quick_btn(
                            "+ 移动端",
                            "mobile",
                            "studio-add-mobile",
                            st.clone(),
                        )))
                        .child(view().flex_1().child(quick_btn(
                            "+ 审批门禁",
                            "gate",
                            "studio-add-gate",
                            st.clone(),
                        ))),
                ),
        )
        .child(view().px(px(10.0)).pb(px(8.0)).child(k::select_pills(
            &[("templates", "模板库"), ("patterns", "积木片段")],
            st.wf_studio.left_tab,
            {
                let c = st.clone();
                move |val| c.studio_set_left_tab(&val.to_string())
            },
            "studio-left-",
        )))
        .child(
            view()
                .flex_1()
                .w_full()
                .overflow_hidden()
                .child(when(
                    {
                        let sig = st.wf_studio.left_tab;
                        move || sig.get() == "templates"
                    },
                    {
                        let c = st.clone();
                        {
                            let w = window_id.to_string();
                            move || tpl_library_view(c.clone(), &w).into_element()
                        }
                    },
                ))
                .child(when(
                    {
                        let sig = st.wf_studio.left_tab;
                        move || sig.get() == "patterns"
                    },
                    {
                        let c = st.clone();
                        move || pattern_library_view(c.clone()).into_element()
                    },
                )),
        )
}

fn cat_chip(val: &str, label: &str, st: Store) -> View {
    let v = val.to_string();
    let v_bg = val.to_string();
    let v_bd = val.to_string();
    let v_tx = val.to_string();
    let cat = st.wf_studio.tpl_category;
    view()
        .px(px(8.0))
        .py(px(3.5))
        .rounded(px(7.0))
        .cursor_pointer()
        .bg(move || {
            if cat.get() == v_bg {
                t::seg_active()
            } else {
                t::hover_tint(0.0)
            }
        })
        .border(px(1.0))
        .border_color(move || {
            if cat.get() == v_bd {
                t::accent().opacity(0.5)
            } else {
                t::hairline()
            }
        })
        .test_id(&format!("studio-cat-filter-{}", val))
        .on_press(move || st.studio_set_tpl_category(&v))
        .child(
            text(label.to_string())
                .text_size(px(10.8))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if cat.get() == v_tx {
                        t::accent_soft()
                    } else {
                        t::text_muted()
                    }
                })
                .number_of_lines(1),
        )
}

fn tpl_library_view(st: Store, window_id: &str) -> View {
    let win_tc = window_id.to_string();
    let cat_row1 = view()
        .flex_row()
        .gap(px(4.0))
        .child(cat_chip("all", "全部", st.clone()))
        .child(cat_chip("delivery", "交付", st.clone()))
        .child(cat_chip("ios", "iOS", st.clone()))
        .child(cat_chip("android", "Android", st.clone()));
    let cat_row2 = view()
        .flex_row()
        .gap(px(4.0))
        .items_center()
        .child(cat_chip("fullstack", "多仓", st.clone()))
        .child(cat_chip("review", "审查", st.clone()))
        .child(cat_chip("custom", "自定义", st.clone()));

    view()
        .flex_col()
        .h_full()
        .w_full()
        .child(
            view()
                .px(px(10.0))
                .pb(px(7.0))
                .flex_col()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_row()
                        .gap(px(6.0))
                        .items_center()
                        .child(view().flex_1().child(studio_input(
                            st.wf_studio.tpl_search,
                            "搜索模板名称或标签…",
                            "input-studio-tpl-search",
                            false,
                            30.0,
                            {
                                let c = st.clone();
                                move |q| c.studio_set_tpl_search(q)
                            },
                        )))
                        .child(dyn_btn(
                            "+ 新建",
                            k::BtnKind::Primary,
                            "studio-new-template-btn",
                            {
                                let c = st.clone();
                                move || c.studio_new_template()
                            },
                        )),
                )
                .child(cat_row1)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(cat_row2)
                        .child(
                            text({
                                let sig = st.wf_studio.tpl_total;
                                move || k::sh(format!("共 {}", sig.get()))
                            })
                            .text_size(px(10.0))
                            .text_color(t::text_muted()),
                        ),
                ),
        )
        .child(
            scroll().flex_1().w_full().child(
                view()
                    .px(px(9.0))
                    .pb(px(14.0))
                    .flex_col()
                    .gap(px(6.0))
                    .child(each(
                        {
                            let s = st.wf_studio.clone();
                            move || {
                                let _ = s.tpl_total.get();
                                s.templates.get()
                            }
                        },
                        |t: &WorkflowTemplateSummary| {
                            format!(
                                "{}|{}|{}|{}",
                                t.id, t.head_version, t.has_draft, t.updated_at
                            )
                        },
                        {
                            let c = st.clone();
                            move |item: ReadSignal<WorkflowTemplateSummary>, _| -> AnyElement {
                                let win_tc_c = win_tc.clone();
                                tpl_card(c.clone(), item.get(), &win_tc_c).into_element()
                            }
                        },
                    ))
                    .child(when(
                        {
                            let sig = st.wf_studio.templates;
                            move || sig.get().is_empty()
                        },
                        || {
                            k::text_label(
                                "没有匹配的模板。可点击「+ 新建」从零设计。",
                                11.0,
                                t::text_muted(),
                            )
                            .into_element()
                        },
                    )),
            ),
        )
}

fn tpl_card(st: Store, t: WorkflowTemplateSummary, window_id: &str) -> View {
    let win_for_open = window_id.to_string();
    let tid = t.id.clone();
    let tid_open = t.id.clone();
    let tid_dup = t.id.clone();
    let tid_arch = t.id.clone();
    let head_v = t.head_version;
    let builtin = t.builtin;
    let has_draft = t.has_draft;
    let node_cnt = t.node_count;
    let cat = t.category.clone();
    let desc = t.description.clone();
    let name = t.name.clone();
    let cur_id = st.wf_studio.current_tpl_id;
    let tid_sel = t.id.clone();

    view()
        .flex_col()
        .rounded(px(10.0))
        .bg(t::card())
        .border(px(1.0))
        .border_color(move || {
            if cur_id.get() == tid_sel {
                t::accent()
            } else {
                t::border()
            }
        })
        .transition_colors()
        .duration(140.0)
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .p(px(10.0))
                .cursor_pointer()
                .test_id(&format!("studio-tpl-card-{}", tid))
                .on_press({
                    let c = st.clone();
                    let w = win_for_open.clone();
                    move || {
                        c.studio_set_window_hint(&w);
                        c.studio_request_open_template(&tid_open)
                    }
                })
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(4.0))
                        .child(
                            text(name.clone())
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t::text())
                                .flex_1()
                                .number_of_lines(1),
                        )
                        .child(k::pill(
                            if builtin {
                                "内置".to_string()
                            } else if has_draft {
                                "草稿".to_string()
                            } else if head_v > 0 {
                                format!("v{}", head_v)
                            } else {
                                "未发布".into()
                            },
                            if builtin {
                                "accent"
                            } else if has_draft {
                                "warn"
                            } else {
                                "ok"
                            },
                        )),
                )
                .child(
                    text(desc.clone())
                        .text_size(px(10.5))
                        .line_height(px(14.5))
                        .text_color(t::text_muted())
                        .number_of_lines(2),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::text_label(
                            format!("{} 节点 · {}", node_cnt, category_zh(&cat)),
                            10.0,
                            t::text_muted(),
                        ))
                        .child(
                            text({
                                let cs = cur_id;
                                let tc = tid.clone();
                                move || {
                                    k::sh(if cs.get() == tc {
                                        "当前已载入"
                                    } else {
                                        ""
                                    })
                                }
                            })
                            .text_size(px(10.0))
                            .text_color(t::accent_soft()),
                        ),
                ),
        )
        .child(when(
            {
                let cs = cur_id;
                let tid_c = tid.clone();
                move || cs.get() == tid_c && !builtin
            },
            {
                let st_w = st.clone();
                let dup_id = tid_dup.clone();
                let arch_id = tid_arch.clone();
                move || {
                    let d_id = dup_id.clone();
                    let a_id = arch_id.clone();
                    view()
                        .flex_row()
                        .gap(px(5.0))
                        .px(px(10.0))
                        .pb(px(8.0))
                        .child(k::btn_small(
                            "另存副本",
                            k::BtnKind::Ghost,
                            &format!("studio-dup-tpl-{}", d_id),
                            {
                                let c = st_w.clone();
                                move || c.studio_duplicate_current_template()
                            },
                        ))
                        .child(k::btn_small(
                            "归档",
                            k::BtnKind::Ghost,
                            &format!("studio-archive-tpl-{}", a_id),
                            {
                                let c = st_w.clone();
                                let target = a_id.clone();
                                move || c.studio_archive_template(&target)
                            },
                        ))
                        .into_element()
                }
            },
        ))
}

fn pattern_library_view(st: Store) -> View {
    let comp_card = |title: &str, desc: &str, kind: &str, tone: &str, stc: Store| -> View {
        let ks = kind.to_string();
        view()
            .flex_row()
            .items_center()
            .gap(px(9.0))
            .p(px(10.0))
            .rounded(px(10.0))
            .bg(t::card())
            .border(px(1.0))
            .border_color(t::border())
            .cursor_pointer()
            .test_id(&format!("studio-palette-card-{}", kind))
            .drag_value(DragValue::new(kind.to_string()))
            .on_press(move || stc.studio_add_node_of_kind(&ks))
            .child(k::dot_tone(tone, 10.0))
            .child(
                view()
                    .flex_1()
                    .flex_col()
                    .gap(px(2.0))
                    .child(k::text_label(title.to_string(), 12.0, t::text()))
                    .child(k::text_label(desc.to_string(), 10.5, t::text_muted())),
            )
            .child(k::pill("+", "accent"))
    };

    let pat_card = |title: &str, desc: &str, pid: &str, tid: &str, stc: Store| -> View {
        let ps = pid.to_string();
        view()
            .flex_col()
            .gap(px(5.0))
            .p(px(10.0))
            .rounded(px(10.0))
            .bg(t::card())
            .border(px(1.0))
            .border_color(t::border())
            .child(k::text_label(title.to_string(), 12.0, t::text()))
            .child(k::text_label(desc.to_string(), 10.5, t::text_muted()))
            .child(
                dyn_btn("插入到画布", k::BtnKind::Secondary, tid, move || {
                    stc.studio_insert_pattern(&ps)
                })
                .self_start(),
            )
    };

    view()
        .flex_col()
        .h_full()
        .w_full()
        .child(
            scroll().flex_1().w_full().child(
                view()
                    .p(px(11.0))
                    .flex_col()
                    .gap(px(8.0))
                    .child(section_title("节点组件（点击添加，拖拽入画布）"))
                    .child(comp_card("智能体实现 Agent", "自主闭环子任务：写码 + 自修复 + 验收", "agent", "accent", st.clone()))
                    .child(comp_card("命令验证 Command", "独立 shell 验收，支持自动重试与失败策略", "command", "ok", st.clone()))
                    .child(comp_card("移动端验收 Mobile", "iOS / Android 构建安装与 UI 断言", "mobile", "ok", st.clone()))
                    .child(comp_card("审批门禁 Gate", "显式人工卡点：批准 / 知情跳过 / 驳回", "gate", "warn", st.clone()))
                    .child(view().pt(px(6.0)).child(section_title("快捷编排积木（整组预连线）")))
                    .child(pat_card("故障修复闭环组", "根因诊断 → 根因修复 → 独立回归复验，自动接在选中节点后。", "repair", "studio-pattern-repair", st.clone()))
                    .child(pat_card("并行双路验证扇出", "并行单测 + 只读代码审查 → 汇合总验收，共享父集成目录。", "fanout", "studio-pattern-fanout", st.clone()))
                    .child(pat_card("交付确认与放行组", "交付摘要 Agent → 人工确认 Gate → 放行后最终复验。", "release", "studio-pattern-release", st.clone()))
                    .child(
                        view()
                            .p(px(10.0))
                            .rounded(px(9.0))
                            .bg(t::well())
                            .child(k::text_label("画布手势：滚轮平移 · ⌘/Ctrl+滚轮缩放 · 点击右侧圆点发起连线 · 点击连线选中后删除 · 拖动卡片移动（网格吸附，Shift 自由移动）· ⌘Z 撤销 / ⌘⇧Z 重做。", 10.8, t::text_muted())),
                    ),
            ),
        )
}

#[derive(Debug, Clone, PartialEq)]
pub struct StudioCardItem {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub kind_label: String,
    pub subline: String,
    pub meta_line: String,
    pub depends_count: usize,
    pub sx: f32,
    pub sy: f32,
    pub sw: f32,
    pub sh: f32,
    pub selected: bool,
    pub connect_src: bool,
    pub status_text: String,
    pub status_tone: String,
    pub has_issue_err: bool,
    pub has_issue_warn: bool,
}

fn edge_color_for_node(pal: &t::Palette, from_status: &str, is_selected: bool) -> Hsla {
    if is_selected {
        return t::hsla(pal.accent);
    }
    match from_status {
        "done" => t::hsla_op(pal.ok, 0.78),
        "waiting_gate" => t::hsla_op(pal.warn, 0.85),
        "failed" => t::hsla_op(pal.bad, 0.85),
        _ => t::hsla_op(pal.accent, 0.52),
    }
}

fn paint_one_edge(
    pal: &t::Palette,
    p_in: Painter,
    from: (f64, f64),
    to: (f64, f64),
    is_sel: bool,
    from_status: &str,
) -> Painter {
    let (x1, y1) = from;
    let (x2, y2) = to;
    let mut p = p_in;
    let sx = (x1 + m::NODE_W) as f32;
    let sy = (y1 + m::NODE_H * 0.5) as f32;
    let tx = x2 as f32;
    let ty = (y2 + m::NODE_H * 0.5) as f32;
    let (c1, c2) = m::bezier_controls(
        x1 + m::NODE_W,
        y1 + m::NODE_H * 0.5,
        x2,
        y2 + m::NODE_H * 0.5,
    );
    let col = edge_color_for_node(pal, from_status, is_sel);

    if is_sel {
        p = p
            .begin_path()
            .move_to(sx, sy)
            .bezier_curve_to(
                point(px(c1.0 as f32), px(c1.1 as f32)),
                point(px(c2.0 as f32), px(c2.1 as f32)),
                point(px(tx), px(ty)),
            )
            .stroke_color(t::hsla_op(pal.accent, 0.2))
            .line_width(10.0)
            .stroke();
    }

    let dashed = from_status == "waiting_gate";
    p = p.begin_path().move_to(sx, sy).bezier_curve_to(
        point(px(c1.0 as f32), px(c1.1 as f32)),
        point(px(c2.0 as f32), px(c2.1 as f32)),
        point(px(tx), px(ty)),
    );
    if dashed {
        p = p.line_dash(&[px(7.0), px(5.0)]);
    }
    p = p
        .stroke_color(col)
        .line_width(if is_sel { 2.8 } else { 1.9 })
        .stroke();
    if dashed {
        p = p.line_dash(&[]);
    }

    let dx = (tx - c2.0 as f32).max(1.0);
    let dy = ty - c2.1 as f32;
    let len = (dx * dx + dy * dy).sqrt().max(1.0);
    let ux = dx / len;
    let uy = dy / len;
    let tip_x = tx - ux * 2.0;
    let tip_y = ty - uy * 2.0;
    let base_x = tip_x - ux * 9.5;
    let base_y = tip_y - uy * 9.5;
    let left_x = base_x - uy * 4.6;
    let left_y = base_y + ux * 4.6;
    let right_x = base_x + uy * 4.6;
    let right_y = base_y - ux * 4.6;
    p.begin_path()
        .move_to(tip_x, tip_y)
        .line_to(left_x, left_y)
        .line_to(right_x, right_y)
        .close_path()
        .fill_color(col)
        .fill()
}

fn studio_canvas_painter(st: Store) -> Painter {
    let s = st.wf_studio.clone();
    let pal = t::current();
    let pan_x = s.pan_x.get();
    let pan_y = s.pan_y.get();
    let z = s.zoom.get().max(0.2) as f32;
    let vw = s.viewport_w.get() as f32;
    let vh = s.viewport_h.get() as f32;
    let positions = s.positions.get();
    let nodes = s.nodes.get();
    let selected_edge = s.selected_edge.get();
    let connect_from = s.connect_from.get();
    let cursor_g = s.cursor_g.get();
    let is_instance = s.mode.get() == "instance";
    let rt = s.runtime_map.get();

    let mut p = Painter::new().fill_color(t::hsla_op(
        pal.border,
        if pal.is_light { 0.85 } else { 0.9 },
    ));
    let mut step = 28.0 * z;
    while step < 18.0 {
        step *= 2.0;
    }
    let ox = (pan_x as f32).rem_euclid(step);
    let oy = (pan_y as f32).rem_euclid(step);
    let mut gx = ox;
    while gx < vw {
        let mut gy = oy;
        while gy < vh {
            p = p.fill_rect(gx, gy, 2.0, 2.0);
            gy += step;
        }
        gx += step;
    }

    p = p.save().translate(pan_x as f32, pan_y as f32).scale(z, z);

    for n in &nodes {
        for d in &n.depends_on {
            let Some(&(x1, y1)) = positions.get(d.as_str()) else {
                continue;
            };
            let Some(&(x2, y2)) = positions.get(&n.id) else {
                continue;
            };
            let is_sel = selected_edge
                .as_ref()
                .map(|(a, b)| a == d && b == &n.id)
                .unwrap_or(false);
            let from_st = if is_instance {
                rt.get(d.as_str()).map(|r| r.status.as_str()).unwrap_or("")
            } else {
                ""
            };
            p = paint_one_edge(&pal, p, (x1, y1), (x2, y2), is_sel, from_st);
        }
    }

    // Live connect preview dashed bezier from source port to cursor.
    if !connect_from.is_empty() {
        if let Some(&(x1, y1)) = positions.get(&connect_from) {
            let sx = (x1 + m::NODE_W) as f32;
            let sy = (y1 + m::NODE_H * 0.5) as f32;
            let ex = cursor_g.0 as f32;
            let ey = cursor_g.1 as f32;
            let (c1, c2) =
                m::bezier_controls(x1 + m::NODE_W, y1 + m::NODE_H * 0.5, cursor_g.0, cursor_g.1);
            p = p
                .begin_path()
                .move_to(sx, sy)
                .bezier_curve_to(
                    point(px(c1.0 as f32), px(c1.1 as f32)),
                    point(px(c2.0 as f32), px(c2.1 as f32)),
                    point(px(ex), px(ey)),
                )
                .line_dash(&[px(6.0), px(4.0)])
                .stroke_color(t::hsla(pal.accent))
                .line_width(2.2)
                .stroke()
                .line_dash(&[]);
            p = p
                .begin_path()
                .arc(ex, ey, 5.0, 0.0, 6.2832)
                .fill_color(t::hsla(pal.accent))
                .fill();
        }
    }

    p.restore()
}

fn minimap_painter(st: Store) -> Painter {
    let s = st.wf_studio.clone();
    let pal = t::current();
    let positions = s.positions.get();
    let nodes = s.nodes.get();
    let mut p = Painter::new();

    // Compute graph bounds of all nodes and map into a 136x76 box.
    let mut min_x = 0.0f64;
    let mut min_y = 0.0f64;
    let mut max_x = 400.0f64;
    let mut max_y = 300.0f64;
    for &(x, y) in positions.values() {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + m::NODE_W);
        max_y = max_y.max(y + m::NODE_H);
    }
    let bw = (max_x - min_x).max(1.0);
    let bh = (max_y - min_y).max(1.0);
    let sc = (136.0 / bw).min(76.0 / bh) as f32;
    let off_x = (136.0 - (bw as f32) * sc) * 0.5 - (min_x as f32) * sc;
    let off_y = (76.0 - (bh as f32) * sc) * 0.5 - (min_y as f32) * sc;

    p = p.fill_color(t::hsla_op(pal.accent, 0.55));
    for n in &nodes {
        if let Some(&(x, y)) = positions.get(&n.id) {
            let rx = x as f32 * sc + off_x;
            let ry = y as f32 * sc + off_y;
            p = p.fill_rect(
                rx,
                ry,
                (m::NODE_W as f32 * sc).max(2.0),
                (m::NODE_H as f32 * sc).max(2.0),
            );
        }
    }
    p
}

fn minimap_jump(st: &Store, local_x: f32, local_y: f32) {
    st.studio_minimap_jump_at(local_x as f64, local_y as f64);
}

fn canvas_area(st: Store) -> View {
    let s = st.wf_studio.clone();

    let items_src = {
        let s = s.clone();
        move || {
            let nodes = s.nodes.get();
            let positions = s.positions.get();
            let pan_x = s.pan_x.get();
            let pan_y = s.pan_y.get();
            let z = s.zoom.get();
            let sel = s.selected_node.get();
            let cf = s.connect_from.get();
            let is_inst = s.mode.get() == "instance";
            let rt = s.runtime_map.get();
            let val = s.validation.get();
            let mut err_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
            let mut warn_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
            for e in &val.errors {
                if let Some(id) = &e.node_id {
                    err_ids.insert(id.clone());
                }
            }
            for w in &val.warnings {
                if let Some(id) = &w.node_id {
                    warn_ids.insert(id.clone());
                }
            }

            nodes
                .iter()
                .map(|n| {
                    let (gx, gy) = positions.get(&n.id).copied().unwrap_or((40.0, 40.0));
                    let subline = match n.kind.as_str() {
                        "command" => {
                            if let Some(c) = n.command.as_deref().filter(|s| !s.trim().is_empty()) {
                                format!("$ {}", c.replace('\n', " "))
                            } else if !n.verify_commands.is_empty() {
                                format!("$ {}", n.verify_commands[0])
                            } else {
                                "继承父任务验收命令".to_string()
                            }
                        }
                        "agent" => n
                            .goal
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .map(|g| g.lines().next().unwrap_or("").to_string())
                            .unwrap_or_else(|| "完成节点职责".into()),
                        "mobile" => {
                            let plat = m::mobile_str(&n.mobile, "platform");
                            let steps_n = n
                                .mobile
                                .as_ref()
                                .and_then(|x| x.get("steps"))
                                .and_then(Value::as_array)
                                .map(|a| a.len())
                                .unwrap_or(0);
                            format!(
                                "{} · {} 步 UI 断言",
                                if plat == "android" { "Android" } else { "iOS" },
                                steps_n
                            )
                        }
                        _ => n
                            .goal
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or("人工审批卡点")
                            .lines()
                            .next()
                            .unwrap_or("人工审批卡点")
                            .to_string(),
                    };
                    let meta_line = {
                        let mut parts = vec![format!("{}m", n.effective_timeout_sec() / 60)];
                        let ar = n.effective_auto_retry();
                        if ar > 0 {
                            parts.push(format!("↻{}", ar));
                        }
                        if n.is_locked_flag() {
                            parts.push("锁定".into());
                        }
                        if n.is_optional() {
                            parts.push("可选".into());
                        }
                        parts.join(" · ")
                    };
                    let (status_text, status_tone) = if is_inst {
                        if let Some(r) = rt.get(&n.id) {
                            if r.blocked_by_child_gate {
                                ("子门禁待裁决".to_string(), "warn".to_string())
                            } else if n.kind == "gate" && r.status == "waiting_gate" {
                                ("待审批".to_string(), "warn".to_string())
                            } else {
                                (
                                    crate::state::node_status_zh(&r.status),
                                    status_tone(&r.status).to_string(),
                                )
                            }
                        } else {
                            ("待执行".to_string(), "muted".to_string())
                        }
                    } else {
                        (String::new(), String::new())
                    };
                    StudioCardItem {
                        id: n.id.clone(),
                        title: if n.title.trim().is_empty() {
                            n.id.clone()
                        } else {
                            n.title.clone()
                        },
                        kind: n.kind.clone(),
                        kind_label: m::node_kind_label_zh(&n.kind).to_string(),
                        subline,
                        meta_line,
                        depends_count: n.depends_on.len(),
                        sx: (pan_x + gx * z) as f32,
                        sy: (pan_y + gy * z) as f32,
                        sw: (m::NODE_W * z) as f32,
                        sh: (m::NODE_H * z) as f32,
                        selected: sel == n.id,
                        connect_src: cf == n.id,
                        status_text,
                        status_tone,
                        has_issue_err: err_ids.contains(&n.id),
                        has_issue_warn: !err_ids.contains(&n.id) && warn_ids.contains(&n.id),
                    }
                })
                .collect::<Vec<StudioCardItem>>()
        }
    };

    view()
        .flex_1()
        .h_full()
        .flex_col()
        .overflow_hidden()
        .bg(t::bg())
        .child(
            view()
                .flex_1()
                .w_full()
                .relative()
                .overflow_hidden()
                .test_id("studio-canvas-area")
                .on_layout({
                    let st_v = st.clone();
                    move |b: &Bounds<Points>| {
                        let w = b.size.width.0 as f64;
                        let h = b.size.height.0 as f64;
                        st_v.studio_set_studio_viewport(w, h);
                    }
                })
                .on_mouse_move({
                    let st_m = st.clone();
                    move |e: &MouseEvent| {
                        st_m.studio_mouse_move(
                            e.page_position.x.0 as f64,
                            e.page_position.y.0 as f64,
                            e.position.x.0 as f64,
                            e.position.y.0 as f64,
                            e.modifiers.shift,
                        );
                    }
                })
                .on_mouse_up({
                    let st_m = st.clone();
                    move |_e: &MouseEvent| st_m.studio_drag_end()
                })
                .on_press_up({
                    let st_m = st.clone();
                    move |_e: &PressEvent| st_m.studio_drag_end()
                })
                .on_wheel({
                    let st_w = st.clone();
                    move |e: &WheelEvent| {
                        let d = e.delta.points(px(20.0));
                        st_w.studio_wheel(
                            d.x.0,
                            d.y.0,
                            e.modifiers.ctrl || e.modifiers.cmd,
                            e.position.x.0 as f64,
                            e.position.y.0 as f64,
                        );
                    }
                })
                .on_drop({
                    let st_d = st.clone();
                    move |e: &DragEvent| {
                        if let Some(kind) = e.value.downcast_ref::<String>() {
                            st_d.studio_drop_palette_on_canvas(
                                kind,
                                e.position.x.0 as f64,
                                e.position.y.0 as f64,
                            );
                        }
                    }
                })
                .child(
                    canvas({
                        let st_p = st.clone();
                        move || studio_canvas_painter(st_p.clone())
                    })
                    .absolute()
                    .inset(px(0.0))
                    .w_full()
                    .h_full()
                    .test_id("studio-canvas-drawing")
                    .on_press({
                        let st_c = st.clone();
                        move |e: &PressEvent| {
                            st_c.studio_canvas_press(e.position.x.0 as f64, e.position.y.0 as f64)
                        }
                    })
                    .on_press_down({
                        let st_c = st.clone();
                        move |e: &PressEvent| {
                            st_c.studio_begin_canvas_pan(
                                e.page_position.x.0 as f64,
                                e.page_position.y.0 as f64,
                            )
                        }
                    }),
                )
                .child(each(items_src, |item: &StudioCardItem| item.id.clone(), {
                    let st_cards = st.clone();
                    move |item: ReadSignal<StudioCardItem>, _| -> AnyElement {
                        node_card(st_cards.clone(), item).into_element()
                    }
                }))
                .child(when(
                    {
                        let sig = s.minimap_open;
                        move || sig.get() && !s.positions.get().is_empty()
                    },
                    {
                        let cb = st.clone();
                        move || {
                            let st_mm = cb.clone();
                            let st_cv = cb.clone();
                            view()
                                .absolute()
                                .right(px(14.0))
                                .bottom(px(14.0))
                                .p(px(6.0))
                                .rounded(px(10.0))
                                .bg(t::card())
                                .border(px(1.0))
                                .border_color(t::border())
                                .shadow_sm()
                                .child(
                                    canvas(move || minimap_painter(st_cv.clone()))
                                        .w(px(136.0))
                                        .h(px(76.0))
                                        .cursor_pointer()
                                        .test_id("studio-minimap")
                                        .on_press(move |e: &PressEvent| {
                                            minimap_jump(&st_mm, e.position.x.0, e.position.y.0);
                                        }),
                                )
                                .into_element()
                        }
                    },
                )),
        )
        .child(canvas_bottom_strip(st.clone()))
}

fn canvas_bottom_strip(st: Store) -> View {
    let s = st.wf_studio.clone();
    view()
        .w_full()
        .h(px(36.0))
        .flex_none()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(12.0))
        .bg(t::bg_side())
        .border_t(px(1.0))
        .border_color(t::hairline())
        .child(
            text({
                let s = s.clone();
                move || {
                    let v = s.validation.get();
                    k::sh(format!(
                        "{} 节点 · {} 连线 · {} 层 · 关键路径 {} · 链路超时上限 {}",
                        v.stats.node_count,
                        v.stats.edge_count,
                        v.stats.layer_count,
                        v.stats.critical_path_length,
                        format_min_sec(v.stats.estimated_timeout_sec),
                    ))
                }
            })
            .text_size(px(10.5))
            .font_family("SF Mono, Menlo, monospace")
            .text_color(t::text_muted())
            .number_of_lines(1),
        )
        .child(
            view()
                .flex_1()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(when(
                    {
                        let sig = s.connect_from;
                        move || !sig.get().is_empty()
                    },
                    {
                        let c = st.clone();
                        move || {
                            let sc = c.clone();
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(k::pill("连线模式", "accent"))
                                .child(
                                    text({
                                        let s = c.wf_studio.clone();
                                        move || {
                                            let from = s.connect_from.get();
                                            let title = s
                                                .nodes
                                                .get()
                                                .into_iter()
                                                .find(|n| n.id == from)
                                                .map(|n| n.title)
                                                .unwrap_or(from);
                                            k::sh(format!(
                                                "从「{}」→ 点击目标节点或左圆点完成",
                                                title
                                            ))
                                        }
                                    })
                                    .text_size(px(11.0))
                                    .text_color(t::accent_soft())
                                    .number_of_lines(1),
                                )
                                .child(k::btn_small(
                                    "取消 (Esc)",
                                    k::BtnKind::Ghost,
                                    "studio-cancel-connect",
                                    move || sc.studio_cancel_connect(),
                                ))
                                .into_element()
                        }
                    },
                ))
                .child(when(
                    {
                        let sig = s.connect_from;
                        let esig = s.selected_edge;
                        move || sig.get().is_empty() && esig.get().is_some()
                    },
                    {
                        let c = st.clone();
                        move || {
                            let sc = c.clone();
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(k::pill("已选连线", "accent"))
                                .child(
                                    text({
                                        let esig = c.wf_studio.selected_edge;
                                        move || {
                                            esig.get()
                                                .map(|(f, t)| k::sh(format!("{} → {}", f, t)))
                                                .unwrap_or_else(|| k::sh(""))
                                        }
                                    })
                                    .text_size(px(11.0))
                                    .text_color(t::text_sec())
                                    .number_of_lines(1),
                                )
                                .child(k::btn_small(
                                    "删除连线 (Del)",
                                    k::BtnKind::Danger,
                                    "studio-delete-edge-btn",
                                    move || sc.studio_delete_selected_edge(),
                                ))
                                .into_element()
                        }
                    },
                ))
                .child(when(
                    {
                        let s = s.clone();
                        move || s.connect_from.get().is_empty() && s.selected_edge.get().is_none()
                    },
                    || {
                        k::text_label(
                            "滚轮平移 · ⌘/Ctrl+滚轮缩放 · 点击节点右圆点连线 · 点击连线可选中删除",
                            10.8,
                            t::text_muted(),
                        )
                        .into_element()
                    },
                )),
        )
        .child(k::btn_small(
            "缩略图",
            k::BtnKind::Ghost,
            "btn-studio-toggle-minimap",
            {
                let c = st.clone();
                move || c.studio_toggle_minimap()
            },
        ))
}

fn node_card(st: Store, item: ReadSignal<StudioCardItem>) -> View {
    let id = item.get().id.clone();
    let id_in = id.clone();
    let id_out = id.clone();

    let kind_tone = match item.get().kind.as_str() {
        "agent" => "accent",
        "command" => "ok",
        "mobile" => "ok",
        "gate" => "warn",
        _ => "accent",
    };

    let outer = view()
        .absolute()
        .left(move || px(item.get().sx))
        .top(move || px(item.get().sy))
        .w(move || px(item.get().sw))
        .h(move || px(item.get().sh));

    let inner_card = view()
        .relative()
        .w_full()
        .h_full()
        .rounded(px(11.0))
        .border_curve(BorderCurve::Continuous)
        .overflow_hidden()
        .bg(t::card())
        .border(move || {
            px(if item.get().selected || item.get().connect_src {
                1.8
            } else {
                1.0
            })
        })
        .border_color(move || {
            let it = item.get();
            if it.selected {
                t::accent()
            } else if it.connect_src {
                t::ok()
            } else if it.has_issue_err {
                t::bad().opacity(0.7)
            } else {
                t::border()
            }
        })
        .shadow_sm()
        .cursor_pointer()
        .test_id(&format!("studio-node-{}", id))
        .on_press({
            let stc = st.clone();
            let nid = id.clone();
            move || stc.studio_node_press(&nid)
        })
        .on_press_down({
            let stc = st.clone();
            let nid = id.clone();
            move |e: &PressEvent| {
                stc.studio_begin_node_drag(
                    &nid,
                    e.page_position.x.0 as f64,
                    e.page_position.y.0 as f64,
                )
            }
        })
        // Left kind color bar (inside rounded card, non-interactive).
        .child(
            view()
                .absolute()
                .left(px(0.0))
                .top(px(10.0))
                .bottom(px(10.0))
                .w(px(3.5))
                .rounded_full()
                .bg(move || match item.get().kind.as_str() {
                    "agent" => t::accent(),
                    "command" => t::ok(),
                    "mobile" => t::cyan(),
                    "gate" => t::warn(),
                    _ => t::accent(),
                }),
        )
        .child(
            view()
                .flex_col()
                .pl(px(14.0))
                .pr(px(10.0))
                .pt(px(9.0))
                .pb(px(8.0))
                .gap(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::pill(
                            {
                                let it = item;
                                move || k::sh(it.get().kind_label.clone())
                            },
                            kind_tone,
                        ))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(when(
                                    {
                                        let it = item;
                                        move || it.get().has_issue_err
                                    },
                                    || k::pill("错误", "bad").into_element(),
                                ))
                                .child(when(
                                    {
                                        let it = item;
                                        move || !it.get().has_issue_err && it.get().has_issue_warn
                                    },
                                    || k::pill("提示", "warn").into_element(),
                                ))
                                .child(when(
                                    {
                                        let s = st.wf_studio.clone();
                                        move || s.mode.get() == "instance"
                                    },
                                    {
                                        move || {
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.0))
                                                .child(
                                                    view()
                                                        .size(px(6.5))
                                                        .rounded_full()
                                                        .flex_none()
                                                        .bg({
                                                            let it = item;
                                                            move || {
                                                                t::tone_color(&it.get().status_tone)
                                                            }
                                                        }),
                                                )
                                                .child(
                                                    text({
                                                        let it = item;
                                                        move || k::sh(it.get().status_text.clone())
                                                    })
                                                    .text_size(px(10.0))
                                                    .text_color({
                                                        let it = item;
                                                        move || t::tone_color(&it.get().status_tone)
                                                    })
                                                    .number_of_lines(1),
                                                )
                                                .into_element()
                                        }
                                    },
                                )),
                        ),
                )
                .child(
                    text(move || k::sh(item.get().title.clone()))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t::text())
                        .truncate()
                        .whitespace_nowrap()
                        .max_w(move || px((item.get().sw - 26.0).max(40.0))),
                )
                .child(
                    text(move || k::sh(item.get().subline.clone()))
                        .text_size(px(10.8))
                        .font_family(if item.get().kind == "command" {
                            "SF Mono, Menlo, monospace"
                        } else {
                            "SF Pro Text, sans-serif"
                        })
                        .text_color(t::text_muted())
                        .truncate()
                        .whitespace_nowrap()
                        .max_w(move || px((item.get().sw - 26.0).max(40.0))),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(move || k::sh(item.get().meta_line.clone()))
                                .text_size(px(10.0))
                                .text_color(t::text_muted())
                                .number_of_lines(1),
                        )
                        .child(
                            text(move || {
                                let c = item.get().depends_count;
                                if c == 0 {
                                    k::sh("起点")
                                } else {
                                    k::sh(format!("依赖 {}", c))
                                }
                            })
                            .text_size(px(10.0))
                            .text_color(t::text_muted())
                            .number_of_lines(1),
                        ),
                ),
        );

    // Ports positioned so their centers sit exactly on the card's left/right edge midpoints.
    let _ = kind_tone;

    let port_in = view()
        .absolute()
        .left(px(-11.0))
        .top(move || px(item.get().sh * 0.5 - 11.0))
        .size(px(22.0))
        .items_center()
        .justify_center()
        .cursor_pointer()
        .test_id(&format!("studio-port-in-{}", id_in))
        .on_press({
            let stc = st.clone();
            move || stc.studio_port_in_press(&id_in)
        })
        .child(
            view()
                .size(px(11.0))
                .rounded_full()
                .bg(move || {
                    if item.get().depends_count > 0 {
                        t::accent()
                    } else {
                        t::card_alt()
                    }
                })
                .border(px(2.0))
                .border_color(t::accent()),
        );

    let port_out = view()
        .absolute()
        .right(px(-11.0))
        .top(move || px(item.get().sh * 0.5 - 11.0))
        .size(px(22.0))
        .items_center()
        .justify_center()
        .cursor_pointer()
        .test_id(&format!("studio-port-out-{}", id_out))
        .on_press({
            let stc = st.clone();
            move || stc.studio_port_out_press(&id_out)
        })
        .child(
            view()
                .size(move || px(if item.get().connect_src { 14.0 } else { 11.0 }))
                .rounded_full()
                .bg(move || {
                    if item.get().connect_src {
                        t::ok()
                    } else {
                        t::accent()
                    }
                })
                .border(px(2.0))
                .border_color(t::card()),
        );

    outer.child(inner_card).child(port_in).child(port_out)
}

fn labeled_input(
    label: &str,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    h: f32,
    cb: impl Fn(&str) + 'static,
) -> View {
    view()
        .flex_col()
        .gap(px(5.0))
        .child(field_label(label))
        .child(studio_input(value, placeholder, test_id, multiline, h, cb))
}

fn right_inspector(st: Store, window_id: &str) -> View {
    let tabs = k::select_pills(
        &[("props", "属性"), ("check", "预检"), ("history", "历史")],
        st.wf_studio.right_tab,
        {
            let c = st.clone();
            move |val| c.studio_select_right_tab(&val.to_string())
        },
        "studio-right-tab-",
    );

    view()
        .w(px(318.0))
        .min_w(px(318.0))
        .h_full()
        .flex_col()
        .bg(t::bg_side())
        .border_l(px(1.0))
        .border_color(t::hairline())
        .child(view().p(px(10.0)).pb(px(8.0)).child(tabs))
        .child(
            view()
                .flex_1()
                .w_full()
                .overflow_hidden()
                .child(when(
                    {
                        let sig = st.wf_studio.right_tab;
                        move || sig.get() == "props"
                    },
                    {
                        let cb = st.clone();
                        {
                            let w = window_id.to_string();
                            move || {
                                scroll()
                                    .w_full()
                                    .h_full()
                                    .child(props_router(cb.clone(), &w))
                                    .into_element()
                            }
                        }
                    },
                ))
                .child(when(
                    {
                        let sig = st.wf_studio.right_tab;
                        move || sig.get() == "check"
                    },
                    {
                        let cb = st.clone();
                        move || {
                            scroll()
                                .w_full()
                                .h_full()
                                .child(check_view(cb.clone()))
                                .into_element()
                        }
                    },
                ))
                .child(when(
                    {
                        let sig = st.wf_studio.right_tab;
                        move || sig.get() == "history"
                    },
                    {
                        let cb = st.clone();
                        move || {
                            scroll()
                                .w_full()
                                .h_full()
                                .child(history_view(cb.clone()))
                                .into_element()
                        }
                    },
                )),
        )
}

fn props_router(st: Store, window_id: &str) -> View {
    let win_node = window_id.to_string();
    let win_global = window_id.to_string();
    let sel_edge = st.wf_studio.selected_edge;
    let sel_node = st.wf_studio.selected_node;
    view()
        .w_full()
        .flex_col()
        .child(when(move || sel_edge.get().is_some(), {
            let cb = st.clone();
            move || edge_props_view(cb.clone()).into_element()
        }))
        .child(when(
            {
                let es = sel_edge;
                move || es.get().is_none() && !sel_node.get().is_empty()
            },
            {
                let cb = st.clone();
                move || node_props_view(cb.clone(), &win_node).into_element()
            },
        ))
        .child(when(
            {
                let es = sel_edge;
                move || es.get().is_none() && sel_node.get().is_empty()
            },
            {
                let cb = st.clone();
                move || global_props_view(cb.clone(), &win_global).into_element()
            },
        ))
}

fn card_section() -> View {
    k::flat_card().flex_col().gap(px(8.0)).p(px(11.0)).w_full()
}

fn global_props_view(st: Store, window_id: &str) -> View {
    let s = st.wf_studio.clone();
    let stats_card = card_section()
        .child(field_label("拓扑统计（实时本地计算）"))
        .child(k::kv_row("节点 / 连线", {
            let s = s.clone();
            move || {
                k::sh(format!(
                    "{} / {}",
                    s.validation.get().stats.node_count,
                    s.validation.get().stats.edge_count
                ))
            }
        }))
        .child(k::kv_row("层数 / 关键路径", {
            let s = s.clone();
            move || {
                k::sh(format!(
                    "{} / {}",
                    s.validation.get().stats.layer_count,
                    s.validation.get().stats.critical_path_length
                ))
            }
        }))
        .child(k::kv_row("链路超时上限合计", {
            let s = s.clone();
            move || {
                k::sh(format_min_sec(
                    s.validation.get().stats.estimated_timeout_sec,
                ))
            }
        }));

    view()
        .flex_col()
        .gap(px(10.0))
        .p(px(12.0))
        .w_full()
        .child(section_title(if st.wf_studio.mode.get() == "template" { "模板全局设置" } else { "实例编排设置" }))
        .child(labeled_input("工作流名称（spec.name）", s.graph_name, "工作流名称", "studio-ins-graph-name", false, 33.0, {
            let c = st.clone(); move |v| c.studio_set_graph_name(v)
        }))
        .child(
            view().flex_col().gap(px(5.0))
                .child(field_label("最大并发节点数（maxParallel）"))
                .child(k::select_pills(
                    &[("1", "1 路"), ("2", "2 路"), ("3", "3 路"), ("4", "4 路"), ("6", "6 路"), ("8", "8 路")],
                    s.max_parallel,
                    {
                        let c = st.clone(); move |v| c.studio_set_max_parallel(&v)
                    },
                    "studio-mp-",
                )),
        )
        .child(stats_card)
        .child(when(
            {
                let s = s.clone();
                move || s.mode.get() == "instance" && !s.instance_source_tpl_id.get().is_empty()
            },
            {
                let cb = st.clone();
                move || {
                    card_section()
                        .child(field_label("模板血缘（派生来源）"))
                        .child(text({
                            let s = cb.wf_studio.clone();
                            move || k::sh(s.instance_source_tpl_id.get())
                        }).text_size(px(10.8)).font_family("SF Mono, Menlo, monospace").text_color(t::accent_soft()))
                        .child(k::text_label(text_val_source_ver(&cb.wf_studio), 10.8, t::text_muted()))
                        .child(k::btn_small("在模板工坊打开源模板", k::BtnKind::Secondary, "studio-view-source-tpl-btn", {
                            let a = cb.clone(); move || {
                                let id = a.wf_studio.instance_source_tpl_id.get();
                                if !id.is_empty() { a.studio_request_open_template(&id); }
                            }
                        }))
                        .into_element()
                }
            },
        ))
        .child(
            card_section()
                .child(field_label("画布可用模板变量（运行时自动替换）"))
                .child(k::mono_label("{{goal}} / {{task.goal}} → 父任务总目标", 10.5, t::text_sec()))
                .child(k::mono_label("{{task.cwd}} → 父工作区集成目录", 10.5, t::text_sec()))
                .child(k::mono_label("{{node.id}} / {{node.title}} → 节点信息", 10.5, t::text_sec())),
        )
        .child(
            card_section()
                .child(field_label("操作提示"))
                .child(k::text_label("点击画布节点编辑其属性；点击右侧圆点进入连线模式后点目标节点即可连线（自动防环）。", 10.8, t::text_muted()))
                .child(
                    view().flex_row().gap(px(6.0))
                        .child(k::btn_small("另存/编辑模板信息", k::BtnKind::Secondary, "studio-global-save-as", {
                            let c = st.clone(); let w = window_id.to_string(); move || { c.studio_set_window_hint(&w); c.studio_open_save_as_modal() }
                        }))
                        .into_element(),
                ),
        )
}

fn text_val_source_ver(s: &crate::state::workflow_studio::WorkflowStudioState) -> String {
    let v = s.instance_source_tpl_ver.get();
    if v > 0 {
        format!("源模板发布版本 v{}", v)
    } else {
        "未记录源模板版本".into()
    }
}

fn edge_props_view(st: Store) -> View {
    view()
        .flex_col()
        .gap(px(10.0))
        .p(px(12.0))
        .w_full()
        .child(section_title("连线依赖详情"))
        .child(
            card_section()
                .child(k::mono_label(text_edge_str(&st), 12.0, t::accent_soft()))
                .child(k::text_label("箭头起点（源节点）完成或跳过后，目标节点才进入待调度集合。删除此连线仅解除前置依赖关系，不删除节点。", 11.0, t::text_muted())),
        )
        .child(
            k::btn_small("删除此连线", k::BtnKind::Danger, "inspector-delete-edge", {
                let c = st.clone(); move || c.studio_delete_selected_edge()
            })
            .self_start(),
        )
        .child(k::btn_small("取消选中", k::BtnKind::Ghost, "studio-deselect-edge", { let c = st.clone(); move || c.studio_clear_selected_edge_ui() }).self_start())
}

fn text_edge_str(st: &Store) -> String {
    st.wf_studio
        .selected_edge
        .get()
        .map(|(f, t)| format!("{}  →  {}", f, t))
        .unwrap_or_default()
}

fn node_props_view(st: Store, window_id: &str) -> View {
    let win_np = window_id.to_string();
    let s = st.wf_studio.clone();
    view()
        .flex_col()
        .gap(px(10.0))
        .p(px(12.0))
        .w_full()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_title("节点属性"))
                .child(k::btn_small(
                    "取消选中",
                    k::BtnKind::Ghost,
                    "studio-deselect-node",
                    {
                        let c = st.clone();
                        move || c.studio_clear_selected_node_ui()
                    },
                )),
        )
        .child(
            view()
                .flex_row()
                .gap(px(6.0))
                .items_center()
                .child(view().flex_1().child(labeled_input(
                    "节点 ID（改名会同步所有引用）",
                    s.sel_id_draft,
                    "节点 ID",
                    "studio-ins-id",
                    false,
                    32.0,
                    {
                        let c = st.clone();
                        move |val| c.studio_set_sel_id_draft_input(&val.to_string())
                    },
                )))
                .child(k::btn_small(
                    "改名",
                    k::BtnKind::Secondary,
                    "studio-rename-node-btn",
                    {
                        let c = st.clone();
                        move || c.studio_commit_selected_rename()
                    },
                )),
        )
        .child(labeled_input(
            "节点标题",
            s.sel_title,
            "输入清晰可读的节点名称",
            "studio-ins-title",
            false,
            33.0,
            {
                let c = st.clone();
                move |v| c.studio_set_sel_title(v)
            },
        ))
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(field_label("节点类型 kind"))
                .child(k::select_pills(
                    &[
                        ("agent", "智能体"),
                        ("command", "命令"),
                        ("mobile", "移动端"),
                        ("gate", "门禁"),
                    ],
                    s.sel_kind,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_kind(&v)
                    },
                    "studio-kind-",
                )),
        )
        .child(when(
            {
                let sig = s.sel_kind;
                move || sig.get() == "agent"
            },
            {
                let cb = st.clone();
                move || agent_fields(cb.clone()).into_element()
            },
        ))
        .child(when(
            {
                let sig = s.sel_kind;
                move || sig.get() == "command"
            },
            {
                let cb = st.clone();
                move || command_fields(cb.clone()).into_element()
            },
        ))
        .child(when(
            {
                let sig = s.sel_kind;
                move || sig.get() == "mobile"
            },
            {
                let cb = st.clone();
                move || mobile_fields(cb.clone()).into_element()
            },
        ))
        .child(when(
            {
                let sig = s.sel_kind;
                move || sig.get() == "gate"
            },
            {
                let cb = st.clone();
                move || gate_fields(cb.clone()).into_element()
            },
        ))
        .child(when(
            {
                let sig = s.sel_kind;
                move || sig.get() != "gate"
            },
            {
                let cb = st.clone();
                move || policy_fields(cb.clone()).into_element()
            },
        ))
        .child(deps_fields(st.clone()))
        .child(
            card_section()
                .child(labeled_input(
                    "工作目录 cwd（留空=父集成目录，支持相对路径）",
                    s.sel_cwd,
                    "例如 apps/ios 或 /abs/path",
                    "studio-ins-cwd",
                    false,
                    32.0,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_cwd(v)
                    },
                ))
                .child(
                    view()
                        .flex_col()
                        .gap(px(4.0))
                        .child(labeled_input(
                            "超时时间 timeoutSec（秒，10..=14400；留空默认）",
                            s.sel_timeout,
                            "900",
                            "studio-ins-timeout",
                            false,
                            32.0,
                            {
                                let c = st.clone();
                                move |v| c.studio_set_sel_timeout(v)
                            },
                        ))
                        .child(when(
                            {
                                let sig = s.sel_timeout;
                                move || Store::timeout_input_invalid(&sig.get())
                            },
                            || {
                                k::text_label(
                                    "超时需为 10..=14400 之间的数字（当前输入尚未生效）",
                                    10.5,
                                    t::bad(),
                                )
                                .into_element()
                            },
                        )),
                )
                .child(labeled_input(
                    "额外受保护文件 protectedPaths（每行一个相对路径）",
                    s.sel_protected,
                    "verify.sh\nscripts/ci.py",
                    "studio-ins-protected",
                    true,
                    52.0,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_protected(v)
                    },
                )),
        )
        .child(when(
            {
                let s = s.clone();
                move || {
                    if s.mode.get() != "instance" {
                        return false;
                    }
                    let id = s.selected_node.get();
                    s.runtime_map.get().contains_key(&id)
                }
            },
            {
                let cb = st.clone();
                move || runtime_node_card(cb.clone()).into_element()
            },
        ))
        .child(
            view()
                .flex_row()
                .gap(px(6.0))
                .child(k::btn_small(
                    "从此连线 →",
                    k::BtnKind::Secondary,
                    "studio-node-connect-btn",
                    {
                        let c = st.clone();
                        move || {
                            let id = c.wf_studio.selected_node.get();
                            if !id.is_empty() {
                                c.studio_port_out_press(&id);
                            }
                        }
                    },
                ))
                .child(k::btn_small(
                    "删除节点",
                    k::BtnKind::Danger,
                    "studio-delete-selected-node",
                    {
                        let c = st.clone();
                        let w = win_np.clone();
                        move || {
                            let id = c.wf_studio.selected_node.get();
                            if !id.is_empty() {
                                c.studio_set_window_hint(&w);
                                c.studio_request_remove_node(&id);
                            }
                        }
                    },
                )),
        )
}

fn agent_fields(st: Store) -> View {
    let s = st.wf_studio.clone();
    card_section()
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(field_label("节点目标 goal（支持 {{goal}} 引用总目标）"))
                        .child(k::btn_small(
                            "插入 {{goal}}",
                            k::BtnKind::Ghost,
                            "studio-insert-goal-var",
                            {
                                let c = st.clone();
                                move || c.studio_insert_goal_placeholder()
                            },
                        )),
                )
                .child(studio_input(
                    s.sel_goal,
                    "描述本节点要交付什么、边界与验收标准",
                    "studio-ins-goal",
                    true,
                    96.0,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_goal(v)
                    },
                )),
        )
        .child(labeled_input(
            "编排备注 notes（注入子任务 prompt）",
            s.sel_notes,
            "补充约束、重点文件或验收要点",
            "studio-ins-notes",
            true,
            52.0,
            {
                let c = st.clone();
                move |v| c.studio_set_sel_notes(v)
            },
        ))
        .child(labeled_input(
            "独立验收命令 verifyCommands（每行一条，留空继承父级）",
            s.sel_verify,
            "cargo test\n./verify.sh",
            "studio-ins-verify",
            true,
            60.0,
            {
                let c = st.clone();
                move |v| c.studio_set_sel_verify(v)
            },
        ))
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(field_label("驱动 Harness（driverKind）"))
                .child(k::select_pills(
                    &[
                        ("", "继承"),
                        ("omp-rpc", "omp"),
                        ("acp:claude", "Claude"),
                        ("acp:codex", "Codex"),
                    ],
                    s.sel_driver_kind,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_driver(&v)
                    },
                    "studio-drv-",
                ))
                .child(studio_input(
                    s.sel_driver_kind,
                    "自定义如 acp:gemini 或 omp-rpc（留空继承父级）",
                    "studio-ins-driver",
                    false,
                    31.0,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_driver(v)
                    },
                )),
        )
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(field_label("自治档位（autonomyProfile）"))
                .child(k::select_pills(
                    &[
                        ("", "继承"),
                        ("A1", "A1 受控"),
                        ("A2", "A2 标准"),
                        ("A3", "A3 自主"),
                    ],
                    s.sel_autonomy,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_autonomy(&v)
                    },
                    "studio-auto-",
                )),
        )
}

fn command_fields(st: Store) -> View {
    let s = st.wf_studio.clone();
    card_section()
        .child(labeled_input("执行命令 command（留空走下方继承顺序）", s.sel_command, "例如 cargo test --workspace 或 ./verify.sh", "studio-ins-command", true, 72.0, {
            let c = st.clone(); move |v| c.studio_set_sel_command(v)
        }))
        .child(labeled_input("备选验收命令 verifyCommands（每行一条）", s.sel_verify, "command 为空时使用这里的多条命令", "studio-ins-verify", true, 56.0, {
            let c = st.clone(); move |v| c.studio_set_sel_verify(v)
        }))
        .child(k::text_label("命令查找顺序：节点 command → 节点 verifyCommands → 父任务验收命令 → 目录自动探测（四者皆空时实例预检报错拒绝裸跑）。", 10.3, t::text_muted()))
}

fn mobile_fields(st: Store) -> View {
    let s = st.wf_studio.clone();
    card_section()
        .child(
            view().flex_col().gap(px(5.0))
                .child(field_label("目标平台 platform"))
                .child(k::select_pills(
                    &[("ios", "iOS"), ("android", "Android")],
                    s.sel_mobile_platform,
                    {
                        let c = st.clone(); move |v| c.studio_set_sel_mobile_platform(&v)
                    },
                    "studio-mplat-",
                )),
        )
        .child(when(
            {
                let sig = s.sel_mobile_platform; move || sig.get() == "ios"
            },
            {
                let cb = st.clone();
                let sig = s.sel_mobile_scheme;
                move || labeled_input("Xcode Scheme", sig, "例如 FutuClient / MyApp", "studio-ins-mscheme", false, 32.0, {
                    let c = cb.clone(); move |v| c.studio_set_sel_mobile_scheme(v)
                }).into_element()
            },
        ))
        .child(
            view().flex_col().gap(px(5.0))
                .child(text({
                    let sig = s.sel_mobile_platform;
                    move || if sig.get() == "android" { k::sh("Package Name（应用包名）") } else { k::sh("Bundle ID") }
                }).text_size(px(11.0)).font_weight(FontWeight::MEDIUM).text_color(t::text_sec()))
                .child(studio_input(s.sel_mobile_id, "bundleId / packageName", "studio-ins-mid", false, 32.0, {
                    let c = st.clone(); move |v| c.studio_set_sel_mobile_id(v)
                })),
        )
        .child(labeled_input("构建命令 buildCommand（留空自动探测工程）", s.sel_mobile_build, "例如 xcodebuild -scheme ... / ./gradlew assembleDebug", "studio-ins-mbuild", true, 50.0, {
            let c = st.clone(); move |v| c.studio_set_sel_mobile_build(v)
        }))
        .child(labeled_input("UI 断言与操作步骤 steps（每行一条）", s.sel_mobile_steps, "tap_text: 登录\nassert_text: 登录成功\nscreenshot: done", "studio-ins-msteps", true, 108.0, {
            let c = st.clone(); move |v| c.studio_set_sel_mobile_steps(v)
        }))
        .child(k::text_label("支持语法：tap_text: / type_text: / assert_text: / assert_not_text: / screenshot: / wait: ms，或直接写一行 JSON（如 {\"action\":\"swipe\",...}）。", 10.2, t::text_muted()))
}

fn gate_fields(st: Store) -> View {
    let s = st.wf_studio.clone();
    card_section()
        .child(labeled_input("审批说明 goal（门禁详情与放行标准）", s.sel_goal, "请确认……后放行", "studio-ins-goal", true, 88.0, {
            let c = st.clone(); move |v| c.studio_set_sel_goal(v)
        }))
        .child(k::text_label("执行到本节点时向父任务发起 workflow_approval 门禁：• 批准通过 → 本节点完成并放行下游；• 知情跳过 → 记审计日志并放行下游；• 驳回 → 整个工作流标记失败（failed）并终止。审批等待期间不阻塞无依赖的并行分支。", 10.8, t::text_sec()))
}

fn policy_fields(st: Store) -> View {
    let s = st.wf_studio.clone();
    card_section()
        .child(
            view().flex_col().gap(px(5.0))
                .child(field_label("失败后自动重试次数（autoRetry，免人工干预自愈）"))
                .child(k::select_pills(
                    &[("0", "0 次"), ("1", "1 次"), ("2", "2 次"), ("3", "3 次")],
                    s.sel_auto_retry,
                    {
                        let c = st.clone(); move |v| c.studio_set_sel_auto_retry(&v)
                    },
                    "studio-ar-",
                )),
        )
        .child(
            view().flex_col().gap(px(5.0))
                .child(field_label("自动重试耗尽后的失败策略（onFailure）"))
                .child(k::select_pills(
                    &[("gate", "人工门禁"), ("skip", "跳过"), ("fail", "终止")],
                    s.sel_on_failure,
                    {
                        let c = st.clone(); move |v| c.studio_set_sel_on_failure(&v)
                    },
                    "studio-of-",
                ))
                .child(k::text_label("门禁=等人裁决（可重试/跳过/标失败/取消）；跳过=不阻塞下游；终止=直接标记工作流 failed。", 10.2, t::text_muted())),
        )
        .child(
            view().flex_row().gap(px(6.0))
                .child(k::toggle_btn("可选 optional", {
                    let sig = s.sel_optional; move || sig.get()
                }, "studio-opt-toggle", {
                    let c = st.clone(); move || { let n = !c.wf_studio.sel_optional.get(); c.studio_set_sel_optional(n); }
                }))
                .child(k::toggle_btn("锁定锚点", {
                    let sig = s.sel_locked; move || sig.get()
                }, "studio-locked-toggle", {
                    let c = st.clone(); move || { let n = !c.wf_studio.sel_locked.get(); c.studio_set_sel_locked(n); }
                })),
        )
}

fn deps_fields(st: Store) -> View {
    let s = st.wf_studio.clone();
    let chips_each = each(
        {
            let s = s.clone();
            move || {
                let cur = s.selected_node.get();
                s.nodes
                    .get()
                    .into_iter()
                    .filter(|n| n.id != cur)
                    .map(|n| (n.id.clone(), n.title.clone()))
                    .collect::<Vec<(String, String)>>()
            }
        },
        |pair: &(String, String)| pair.0.clone(),
        {
            let st_items = st.clone();
            move |item: ReadSignal<(String, String)>, _| -> AnyElement {
                let dep_id = item.get().0.clone();
                let dep_lbl = item.get().1.clone();
                let dep_bg = dep_id.clone();
                let dep_bd = dep_id.clone();
                let dep_tx = dep_id.clone();
                let s = st_items.wf_studio.clone();
                view()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(7.0))
                    .border(px(1.0))
                    .cursor_pointer()
                    .test_id(&format!("studio-dep-chip-{}", dep_id))
                    .bg(move || {
                        let cur = s.selected_node.get();
                        let active = s
                            .nodes
                            .get()
                            .iter()
                            .any(|n| n.id == cur && n.depends_on.contains(&dep_bg));
                        if active {
                            t::accent().opacity(0.22)
                        } else {
                            t::card()
                        }
                    })
                    .border_color(move || {
                        let cur = s.selected_node.get();
                        let active = s
                            .nodes
                            .get()
                            .iter()
                            .any(|n| n.id == cur && n.depends_on.contains(&dep_bd));
                        if active { t::accent() } else { t::border() }
                    })
                    .on_press({
                        let stc = st_items.clone();
                        move || stc.studio_toggle_selected_dep(&item.get().0)
                    })
                    .child(
                        text(format!("{} ({})", dep_lbl, dep_id))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || {
                                let cur = s.selected_node.get();
                                let active = s
                                    .nodes
                                    .get()
                                    .iter()
                                    .any(|n| n.id == cur && n.depends_on.contains(&dep_tx));
                                if active {
                                    t::accent_soft()
                                } else {
                                    t::text_sec()
                                }
                            })
                            .number_of_lines(1),
                    )
                    .into_element()
            }
        },
    );

    card_section()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(field_label("前置依赖（点击连线/切换，自动防环）"))
                .child(
                    view()
                        .flex_row()
                        .gap(px(4.0))
                        .child(k::btn_small(
                            "接末端",
                            k::BtnKind::Ghost,
                            "studio-deps-tail",
                            {
                                let c = st.clone();
                                move || c.studio_deps_preset("tail")
                            },
                        ))
                        .child(k::btn_small(
                            "起点",
                            k::BtnKind::Ghost,
                            "studio-deps-root",
                            {
                                let c = st.clone();
                                move || c.studio_deps_preset("root")
                            },
                        )),
                ),
        )
        .child(view().flex_row().flex_wrap().gap(px(5.0)).child(chips_each))
}

fn runtime_node_card(st: Store) -> View {
    let s = st.wf_studio.clone();
    let info_text = {
        let s = s.clone();
        move || {
            let id = s.selected_node.get();
            if let Some(r) = s.runtime_map.get().get(&id) {
                let mut base = format!(
                    "状态：{} · 尝试 {} 次",
                    crate::state::node_status_zh(&r.status),
                    r.attempt
                );
                if !r.child_status.is_empty() {
                    base.push_str(&format!(" · 子任务 {}", r.child_status));
                }
                if r.child_open_gates > 0 {
                    base.push_str(&format!(" · 子门禁 {} 个待裁决", r.child_open_gates));
                }
                base
            } else {
                String::new()
            }
        }
    };
    let summary_text = {
        let s = s.clone();
        move || {
            let id = s.selected_node.get();
            s.runtime_map
                .get()
                .get(&id)
                .map(|r| r.summary.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "暂无运行摘要".into())
        }
    };

    card_section()
        .child(field_label("实例运行态（实时轮询）"))
        .child(
            text(info_text)
                .text_size(px(11.2))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t::accent_soft()),
        )
        .child(
            text(summary_text)
                .text_size(px(10.8))
                .line_height(px(15.0))
                .text_color(t::text_sec())
                .number_of_lines(4),
        )
        .child(
            view()
                .flex_row()
                .gap(px(6.0))
                .child(k::btn_small(
                    "打开子任务",
                    k::BtnKind::Secondary,
                    "studio-open-child-btn",
                    {
                        let c = st.clone();
                        move || {
                            let id = c.wf_studio.selected_node.get();
                            if let Some(r) = c.wf_studio.runtime_map.get().get(&id) {
                                if !r.child_task_id.is_empty() {
                                    c.select_task(&r.child_task_id);
                                }
                            }
                        }
                    },
                ))
                .child(k::btn_small(
                    "立即重跑",
                    k::BtnKind::Primary,
                    "studio-retry-live-node",
                    {
                        let c = st.clone();
                        move || {
                            let id = c.wf_studio.selected_node.get();
                            if !id.is_empty() {
                                c.studio_retry_live_node(&id, false);
                            }
                        }
                    },
                ))
                .child(k::btn_small(
                    "取消运行",
                    k::BtnKind::Ghost,
                    "studio-cancel-live-node",
                    {
                        let c = st.clone();
                        move || {
                            let id = c.wf_studio.selected_node.get();
                            if !id.is_empty() {
                                c.studio_cancel_live_node(&id);
                            }
                        }
                    },
                )),
        )
}

fn issue_item_card(
    st: Store,
    iss: &crate::types::ValidationIssue,
    is_err: bool,
    idx: usize,
) -> View {
    let tone = if is_err { "bad" } else { "warn" };
    let bg_tone = if is_err {
        t::bad().opacity(0.08)
    } else {
        t::warn().opacity(0.08)
    };
    let kind_short = if is_err { "err" } else { "warn" };
    let nid = iss.node_id.clone().unwrap_or_default();
    let has_node = !nid.is_empty();
    let row_id = format!("studio-issue-{}-{}", kind_short, idx);
    let btn_id = format!("studio-issue-locate-{}-{}", kind_short, idx);

    view()
        .flex_col()
        .gap(px(5.0))
        .p(px(9.0))
        .rounded(px(8.0))
        .bg(bg_tone)
        .test_id(&row_id)
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(k::pill(if is_err { "错误" } else { "警告" }, tone))
                .child(k::text_label(iss.code.clone(), 10.0, t::text_muted())),
        )
        .child(k::text_label(iss.message.clone(), 11.0, t::text()))
        .child(when(move || has_node, {
            let c = st.clone();
            move || {
                k::btn_small("在画布定位节点", k::BtnKind::Secondary, &btn_id, {
                    let a = c.clone();
                    let target = nid.clone();
                    move || a.studio_locate_issue(&target)
                })
                .into_element()
            }
        }))
}

fn check_view(st: Store) -> View {
    let v_sig = st.wf_studio.validation;

    view()
        .flex_col()
        .gap(px(10.0))
        .p(px(12.0))
        .w_full()
        .child(
            view().flex_row().items_center().justify_between()
                .child(section_title("工作流预检报告"))
                .child(k::btn_small("重新预检", k::BtnKind::Secondary, "studio-run-preflight-btn", {
                    let c = st.clone(); move || c.studio_run_server_preflight_now()
                })),
        )
        .child(
            view()
                .w_full()
                .p(px(11.0))
                .rounded(px(10.0))
                .bg(move || {
                    let v = v_sig.get();
                    if !v.ok { t::bad().opacity(0.1) } else if !v.warnings.is_empty() { t::warn().opacity(0.1) } else { t::ok().opacity(0.1) }
                })
                .border(px(1.0))
                .border_color(move || {
                    let v = v_sig.get();
                    if !v.ok { t::bad().opacity(0.35) } else if !v.warnings.is_empty() { t::warn().opacity(0.35) } else { t::ok().opacity(0.35) }
                })
                .child(
                    text({
                        move || {
                            let v = v_sig.get();
                            k::sh(if !v.ok {
                                format!("预检未通过：{} 个错误 · {} 条警告", v.errors.len(), v.warnings.len())
                            } else if !v.warnings.is_empty() {
                                format!("预检通过 · {} 条警告建议关注 · {} 条提示", v.warnings.len(), v.hints.len())
                            } else {
                                format!("预检通过 · 0 错误 0 警告 · {} 条提示", v.hints.len())
                            })
                        }
                    })
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || {
                        let v = v_sig.get();
                        if !v.ok { t::bad() } else if !v.warnings.is_empty() { t::warn() } else { t::ok() }
                    }),
                ),
        )
        .child(when(
            {
                let v = v_sig; move || v.get().errors.is_empty()
            },
            || k::text_label("无阻断错误（可以保存并发布/运行；仍需关注下方警告）", 11.0, t::ok()).into_element(),
        ))
        .child(
            view()
                .flex_col()
                .gap(px(6.0))
                .child(field_label("阻断错误列表（点击按钮可在画布定位节点）"))
                .child(each(
                    move || v_sig.get().errors.into_iter().enumerate().map(|(i, e)| (i, e)).collect::<Vec<_>>(),
                    |pair: &(usize, crate::types::ValidationIssue)| format!("{}-{}-{}", pair.0, pair.1.code, pair.1.node_id.clone().unwrap_or_default()),
                    {
                        let st_e = st.clone();
                        move |item: ReadSignal<(usize, crate::types::ValidationIssue)>, _| -> AnyElement {
                            let (i, e) = item.get();
                            issue_item_card(st_e.clone(), &e, true, i).into_element()
                        }
                    },
                )),
        )
        .child(
            view()
                .flex_col()
                .gap(px(6.0))
                .child(field_label("警告建议列表"))
                .child(each(
                    move || v_sig.get().warnings.into_iter().enumerate().map(|(i, e)| (i, e)).collect::<Vec<_>>(),
                    |pair: &(usize, crate::types::ValidationIssue)| format!("{}-{}-{}", pair.0, pair.1.code, pair.1.node_id.clone().unwrap_or_default()),
                    {
                        let st_w = st.clone();
                        move |item: ReadSignal<(usize, crate::types::ValidationIssue)>, _| -> AnyElement {
                            let (i, e) = item.get();
                            issue_item_card(st_w.clone(), &e, false, i).into_element()
                        }
                    },
                )),
        )
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(field_label("良性提示（继承与默认值说明）"))
                .child(each(
                    move || v_sig.get().hints,
                    |h: &crate::types::ValidationIssue| format!("{}|{}", h.code, h.message),
                    |item: ReadSignal<crate::types::ValidationIssue>, _| -> AnyElement {
                        view()
                            .p(px(8.0))
                            .rounded(px(7.0))
                            .bg(t::card_alt())
                            .child(text({
                                let it = item;
                                move || k::sh(it.get().message.clone())
                            }).text_size(px(10.5)).text_color(t::text_sec()))
                            .into_element()
                    },
                )),
        )
        .child(
            card_section()
                .child(field_label("拓扑与规模"))
                .child(text({
                    let st_s = st.clone();
                    move || k::sh(text_stats(&st_s))
                }).text_size(px(10.8)).text_color(t::text_sec()))
                .child(k::text_label("保存草稿允许暂时存在警告；发布版本或「保存并运行」前会阻断 error 级错误。实例模式 command 节点若无固定命令且无父级验收命令将报阻断错误。", 10.2, t::text_muted())),
        )
}

fn text_stats(st: &Store) -> String {
    let v = st.wf_studio.validation.get();
    format!(
        "节点 {} · 连线 {} · 层数 {} · 关键路径 {} 层 · 连通分量 {} · maxParallel {} · 预计链路超时 {}",
        v.stats.node_count,
        v.stats.edge_count,
        v.stats.layer_count,
        v.stats.critical_path_length,
        v.stats.components,
        v.stats.max_parallel,
        format_min_sec(v.stats.estimated_timeout_sec)
    )
}

fn history_view(st: Store) -> View {
    let mode_sig = st.wf_studio.mode;
    view()
        .flex_col()
        .w_full()
        .child(when(move || mode_sig.get() == "template", {
            let cb = st.clone();
            move || tpl_history_body(cb.clone()).into_element()
        }))
        .child(when(move || mode_sig.get() == "instance", {
            let cb = st.clone();
            move || inst_history_body(cb.clone()).into_element()
        }))
}

fn diff_lines_view(
    title_sig: impl IntoReactive<SharedString>,
    lines_sig: Signal<Vec<String>>,
) -> View {
    view()
        .flex_col()
        .gap(px(4.0))
        .child(
            text(title_sig)
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t::accent_soft()),
        )
        .child(each(
            move || lines_sig.get(),
            |l: &String| l.clone(),
            |item: ReadSignal<String>, _| -> AnyElement {
                text(move || k::sh(item.get()))
                    .text_size(px(10.8))
                    .font_family("SF Mono, Menlo, monospace")
                    .text_color(t::text_sec())
                    .into_element()
            },
        ))
}

fn tpl_history_body(st: Store) -> View {
    let s = st.wf_studio.clone();

    let live_diff_card = view()
        .flex_col()
        .gap(px(5.0))
        .p(px(11.0))
        .rounded(px(10.0))
        .bg(t::card())
        .border(px(1.0))
        .border_color(t::border())
        .child(field_label("当前画布 vs 最近已发布版本"))
        .child(
            text({
                let st_pub_d = st.clone();
                move || k::sh(st_pub_d.studio_publish_diff_summary())
            })
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(t::accent_soft()),
        );

    view()
        .flex_col()
        .gap(px(10.0))
        .p(px(12.0))
        .w_full()
        .child(section_title("模板版本历史（不可变快照）"))
        .child(live_diff_card)
        .child(when(
            {
                let s = s.clone();
                move || s.loaded_from_draft.get() && s.current_tpl_head_version.get() > 0
            },
            {
                let cb = st.clone();
                move || {
                    k::btn_small(
                        "放弃草稿预览，载入已发布版",
                        k::BtnKind::Secondary,
                        "studio-use-published-btn",
                        {
                            let a = cb.clone();
                            move || a.studio_use_published_instead_of_draft()
                        },
                    )
                    .into_element()
                }
            },
        ))
        .child(when(
            {
                let s = s.clone();
                move || s.versions.get().is_empty()
            },
            || {
                k::text_label(
                    "当前模板尚无发布版本记录。点击工具栏「发布 / 另存模板」创建首个不可变版本。",
                    10.8,
                    t::text_muted(),
                )
                .into_element()
            },
        ))
        .child(each(
            {
                let s = s.clone();
                move || s.versions.get()
            },
            |v: &crate::types::WorkflowTemplateVersionMeta| v.version.to_string(),
            {
                let st_items = st.clone();
                move |item: ReadSignal<crate::types::WorkflowTemplateVersionMeta>,
                      _|
                      -> AnyElement {
                    let ver = item.get().version;
                    let note = item.get().note.clone();
                    let ts = item.get().created_at;
                    let nc = item.get().node_count;
                    let s = st_items.wf_studio.clone();
                    view()
                        .flex_col()
                        .gap(px(6.0))
                        .p(px(10.0))
                        .rounded(px(9.0))
                        .bg(t::card())
                        .border(px(1.0))
                        .border_color(move || {
                            if s.current_tpl_head_version.get() == ver {
                                t::accent().opacity(0.6)
                            } else {
                                t::border()
                            }
                        })
                        .test_id(&format!("studio-tpl-version-{}", ver))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(k::text_label(
                                    format!("v{} · {} 节点", ver, nc),
                                    11.8,
                                    t::text(),
                                ))
                                .child(k::pill(
                                    {
                                        let s = s.clone();
                                        move || {
                                            if item.get().version
                                                == s.current_tpl_head_version.get()
                                            {
                                                k::sh("最新发布")
                                            } else {
                                                k::sh("历史版本")
                                            }
                                        }
                                    },
                                    "accent",
                                )),
                        )
                        .child(k::text_label(
                            if note.is_empty() {
                                "（无版本备注）".to_string()
                            } else {
                                note
                            },
                            10.8,
                            t::text_sec(),
                        ))
                        .child(k::text_label(
                            crate::timeline::format_time_hms(ts),
                            10.0,
                            t::text_muted(),
                        ))
                        .child(
                            view()
                                .flex_row()
                                .gap(px(4.0))
                                .child(k::btn_small(
                                    "对比",
                                    k::BtnKind::Ghost,
                                    &format!("studio-tpl-ver-diff-{}", ver),
                                    {
                                        let c = st_items.clone();
                                        move || c.studio_compare_template_version(ver)
                                    },
                                ))
                                .child(k::btn_small(
                                    "载入画布",
                                    k::BtnKind::Secondary,
                                    &format!("studio-tpl-ver-load-{}", ver),
                                    {
                                        let c = st_items.clone();
                                        move || c.studio_load_version_to_canvas(ver)
                                    },
                                ))
                                .child(k::btn_small(
                                    "回滚发布",
                                    k::BtnKind::Ghost,
                                    &format!("studio-tpl-ver-rb-{}", ver),
                                    {
                                        let c = st_items.clone();
                                        move || c.studio_rollback_template_version(ver)
                                    },
                                )),
                        )
                        .into_element()
                }
            },
        ))
        .child(when(
            {
                let sig = s.history_diff_title;
                move || !sig.get().is_empty()
            },
            {
                let s = s.clone();
                move || {
                    diff_lines_view(
                        {
                            let sig = s.history_diff_title;
                            move || sig.get()
                        },
                        s.history_diff_lines,
                    )
                    .into_element()
                }
            },
        ))
}

fn inst_history_body(st: Store) -> View {
    let s = st.wf_studio.clone();

    let local_diff_card = view()
        .flex_col()
        .gap(px(5.0))
        .p(px(11.0))
        .rounded(px(10.0))
        .bg(t::card())
        .border(px(1.0))
        .border_color(move || {
            if s.graph_dirty.get() {
                t::warn().opacity(0.6)
            } else {
                t::border()
            }
        })
        .child(field_label("本地画布 vs 线上实例图（应用前预览）"))
        .child(
            text({
                let s = s.clone();
                let st_id_s = st.clone();
                move || {
                    let summary = st_id_s.studio_instance_diff_summary();
                    k::sh(format!(
                        "{}（基于图 v{}）",
                        summary,
                        s.base_graph_version.get()
                    ))
                }
            })
            .text_size(px(11.2))
            .font_weight(FontWeight::MEDIUM)
            .text_color(t::accent_soft()),
        )
        .child(each(
            {
                let st_id_l = st.clone();
                move || st_id_l.studio_instance_diff_lines()
            },
            |l: &String| l.clone(),
            |item: ReadSignal<String>, _| -> AnyElement {
                text(move || k::sh(item.get()))
                    .text_size(px(10.8))
                    .font_family("SF Mono, Menlo, monospace")
                    .text_color(t::text_sec())
                    .number_of_lines(2)
                    .into_element()
            },
        ));

    view()
        .flex_col()
        .gap(px(10.0))
        .p(px(12.0))
        .w_full()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(section_title("实例图变更历史"))
                .child(k::btn_small(
                    "刷新",
                    k::BtnKind::Ghost,
                    "studio-refresh-graph-history-btn",
                    {
                        let c = st.clone();
                        move || c.refresh_studio_graph_history()
                    },
                )),
        )
        .child(local_diff_card)
        .child(each(
            {
                let s = s.clone();
                move || s.graph_history.get()
            },
            |h: &crate::types::HistoryVersionItem| h.graph_version.to_string(),
            {
                let st_items = st.clone();
                move |item: ReadSignal<crate::types::HistoryVersionItem>, _| -> AnyElement {
                    let gv = item.get().graph_version;
                    let actor = item.get().actor.clone();
                    let reason = item.get().reason.clone();
                    let ts = item.get().created_at;
                    let nc = item.get().node_count;
                    let s = st_items.wf_studio.clone();
                    view()
                        .flex_col()
                        .gap(px(5.0))
                        .p(px(10.0))
                        .rounded(px(9.0))
                        .bg(t::card())
                        .border(px(1.0))
                        .border_color(t::border())
                        .test_id(&format!("studio-graph-version-{}", gv))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(k::text_label(
                                    format!("图 v{} · {} 节点", gv, nc),
                                    11.8,
                                    t::text(),
                                ))
                                .child(
                                    text(move || {
                                        k::sh(if s.base_graph_version.get() == gv {
                                            "当前基准"
                                        } else {
                                            ""
                                        })
                                    })
                                    .text_size(px(10.0))
                                    .text_color(t::ok()),
                                ),
                        )
                        .child(k::text_label(
                            format!(
                                "{} · {}",
                                if actor.is_empty() { "system" } else { &actor },
                                if reason.is_empty() {
                                    "图变更"
                                } else {
                                    &reason
                                }
                            ),
                            10.5,
                            t::text_sec(),
                        ))
                        .child(k::text_label(
                            crate::timeline::format_time_hms(ts),
                            10.0,
                            t::text_muted(),
                        ))
                        .child(
                            view()
                                .flex_row()
                                .gap(px(5.0))
                                .child(k::btn_small(
                                    "对比当前画布",
                                    k::BtnKind::Ghost,
                                    &format!("studio-graph-ver-diff-{}", gv),
                                    {
                                        let c = st_items.clone();
                                        move || c.studio_compare_graph_version(gv)
                                    },
                                ))
                                .child(k::btn_small(
                                    "回滚到此版本",
                                    k::BtnKind::Secondary,
                                    &format!("studio-graph-ver-rb-{}", gv),
                                    {
                                        let c = st_items.clone();
                                        move || c.studio_rollback_graph_version(gv)
                                    },
                                )),
                        )
                        .into_element()
                }
            },
        ))
        .child(when(
            {
                let sig = s.history_diff_title;
                move || !sig.get().is_empty()
            },
            {
                let s = s.clone();
                move || {
                    diff_lines_view(
                        {
                            let sig = s.history_diff_title;
                            move || sig.get()
                        },
                        s.history_diff_lines,
                    )
                    .into_element()
                }
            },
        ))
}
