use super::{dyn_btn, section_title};
use crate::state::Store;
use crate::theme as t;
use crate::types::WorkflowTemplateSummary;
use crate::ui_copy;
use crate::ui_kit as k;
use nsh_core::prelude::*;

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

pub(super) fn left_panel(st: Store, window_id: &str) -> View {
    let quick_btn = |label: &str, kind: &str, tid: &str, stc: Store| -> nsh_base::ButtonElement {
        let k_s = kind.to_string();
        dyn_btn(label.to_string(), k::BtnKind::Secondary, tid, move || {
            stc.studio_add_node_of_kind(&k_s)
        })
    };

    view()
        .w(px(232.0))
        .min_w(px(232.0))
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
                        .child(when(
                            {
                                let st_mob_c = st.clone();
                                move || {
                                    st_mob_c.supports_feature(
                                        workstation_desktop_core::DesktopFeature::MobileNode,
                                    )
                                }
                            },
                            {
                                let st_mob = st.clone();
                                move || {
                                    view()
                                        .flex_1()
                                        .child(quick_btn(
                                            "+ 移动端",
                                            "mobile",
                                            "studio-add-mobile",
                                            st_mob.clone(),
                                        ))
                                        .into_element()
                                }
                            },
                        ))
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

fn cat_chip(val: &str, label: &str, st: Store) -> nsh_base::ButtonElement {
    let v = val.to_string();
    let v_bg = val.to_string();
    let v_bd = val.to_string();
    let v_tx = val.to_string();
    let v_sel = val.to_string();
    let cat = st.wf_studio.tpl_category;
    k::interactive_row(&format!("studio-cat-filter-{}", val), move || {
        st.studio_set_tpl_category(&v)
    })
    .px(px(8.0))
    .py(px(3.5))
    .rounded(px(7.0))
    .selected(move || cat.get() == v_sel)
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
                        .items_end()
                        .child(view().flex_1().min_w(px(0.0)).child(
                            k::labeled_text_field_on_change(
                                ui_copy::STUDIO_FIELD_TPL_SEARCH,
                                st.wf_studio.tpl_search,
                                "搜索模板名称或标签…",
                                "input-studio-tpl-search",
                                false,
                                30.0,
                                {
                                    let c = st.clone();
                                    move |q| c.studio_set_tpl_search(q)
                                },
                            ),
                        ))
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
            k::interactive_row(&format!("studio-tpl-card-{}", tid), {
                let c = st.clone();
                let w = win_for_open.clone();
                move || {
                    c.studio_set_window_hint(&w);
                    c.studio_request_open_template(&tid_open)
                }
            })
            .w_full()
            .flex_col()
            .gap(px(5.0))
            .p(px(10.0))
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
        view().drag_value(DragValue::new(kind.to_string())).child(
            k::interactive_row(&format!("studio-palette-card-{}", kind), move || {
                stc.studio_add_node_of_kind(&ks)
            })
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(9.0))
            .p(px(10.0))
            .rounded(px(10.0))
            .bg(t::card())
            .border(px(1.0))
            .border_color(t::border())
            .child(k::dot_tone(tone, 10.0))
            .child(
                view()
                    .flex_1()
                    .flex_col()
                    .gap(px(2.0))
                    .child(k::text_label(title.to_string(), 12.0, t::text()))
                    .child(k::text_label(desc.to_string(), 10.5, t::text_muted())),
            )
            .child(k::pill("+", "accent")),
        )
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
