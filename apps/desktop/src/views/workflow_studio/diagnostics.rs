use super::format_min_sec;
use super::inspector::card_section;
use crate::state::Store;
use crate::theme as t;
use crate::ui_copy;
use crate::ui_kit as k;
use nsh_core::prelude::*;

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
                .child(k::text_label(
                    ui_copy::studio_validation_code_label(&iss.code),
                    10.5,
                    t::text_muted(),
                )),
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

pub(super) fn check_view(st: Store) -> View {
    let v_sig = st.wf_studio.validation;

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
                .child(k::heading("工作流预检报告", t::typography::SIZE_MD))
                .child(k::btn_small(
                    "重新预检",
                    k::BtnKind::Secondary,
                    "studio-run-preflight-btn",
                    {
                        let c = st.clone();
                        move || c.studio_run_server_preflight_now()
                    },
                )),
        )
        .child(
            view()
                .w_full()
                .p(px(11.0))
                .rounded(px(10.0))
                .bg(move || {
                    let v = v_sig.get();
                    if !v.ok {
                        t::bad().opacity(0.1)
                    } else if !v.warnings.is_empty() {
                        t::warn().opacity(0.1)
                    } else {
                        t::ok().opacity(0.1)
                    }
                })
                .border(px(1.0))
                .border_color(move || {
                    let v = v_sig.get();
                    if !v.ok {
                        t::bad().opacity(0.35)
                    } else if !v.warnings.is_empty() {
                        t::warn().opacity(0.35)
                    } else {
                        t::ok().opacity(0.35)
                    }
                })
                .child(
                    text({
                        move || {
                            let v = v_sig.get();
                            k::sh(if !v.ok {
                                format!(
                                    "预检未通过：{} 个错误 · {} 条警告",
                                    v.errors.len(),
                                    v.warnings.len()
                                )
                            } else if !v.warnings.is_empty() {
                                format!(
                                    "预检通过 · {} 条警告建议关注 · {} 条提示",
                                    v.warnings.len(),
                                    v.hints.len()
                                )
                            } else {
                                format!("预检通过 · 0 错误 0 警告 · {} 条提示", v.hints.len())
                            })
                        }
                    })
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || {
                        let v = v_sig.get();
                        if !v.ok {
                            t::bad()
                        } else if !v.warnings.is_empty() {
                            t::warn()
                        } else {
                            t::ok()
                        }
                    }),
                ),
        )
        .child(when(
            {
                let v = v_sig;
                move || v.get().errors.is_empty()
            },
            || {
                k::text_label(
                    "无阻断错误（可以保存并发布/运行；仍需关注下方警告）",
                    11.0,
                    t::ok(),
                )
                .into_element()
            },
        ))
        .child(
            view()
                .flex_col()
                .gap(px(6.0))
                .child(k::field_label("阻断错误列表（点击按钮可在画布定位节点）"))
                .child(each(
                    move || {
                        v_sig
                            .get()
                            .errors
                            .into_iter()
                            .enumerate()
                            .collect::<Vec<_>>()
                    },
                    |pair: &(usize, crate::types::ValidationIssue)| {
                        format!(
                            "{}-{}-{}",
                            pair.0,
                            pair.1.code,
                            pair.1.node_id.clone().unwrap_or_default()
                        )
                    },
                    {
                        let st_e = st.clone();
                        move |item: ReadSignal<(usize, crate::types::ValidationIssue)>,
                              _|
                              -> AnyElement {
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
                .child(k::field_label("警告建议列表"))
                .child(each(
                    move || {
                        v_sig
                            .get()
                            .warnings
                            .into_iter()
                            .enumerate()
                            .collect::<Vec<_>>()
                    },
                    |pair: &(usize, crate::types::ValidationIssue)| {
                        format!(
                            "{}-{}-{}",
                            pair.0,
                            pair.1.code,
                            pair.1.node_id.clone().unwrap_or_default()
                        )
                    },
                    {
                        let st_w = st.clone();
                        move |item: ReadSignal<(usize, crate::types::ValidationIssue)>,
                              _|
                              -> AnyElement {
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
                .child(k::field_label("良性提示（继承与默认值说明）"))
                .child(each(
                    move || v_sig.get().hints,
                    |h: &crate::types::ValidationIssue| format!("{}|{}", h.code, h.message),
                    |item: ReadSignal<crate::types::ValidationIssue>, _| -> AnyElement {
                        view()
                            .p(px(8.0))
                            .rounded(px(7.0))
                            .bg(t::card_alt())
                            .child(
                                text({
                                    let it = item;
                                    move || k::sh(it.get().message.clone())
                                })
                                .text_size(px(10.5))
                                .text_color(t::text_sec()),
                            )
                            .into_element()
                    },
                )),
        )
        .child(
            card_section()
                .child(k::field_label("拓扑与规模"))
                .child(
                    text({
                        let st_s = st.clone();
                        move || k::sh(text_stats(&st_s))
                    })
                    .text_size(px(10.8))
                    .text_color(t::text_sec()),
                )
                .child(k::text_label(
                    ui_copy::STUDIO_DIAG_FOOTER_HINT,
                    10.2,
                    t::text_muted(),
                )),
        )
}

fn text_stats(st: &Store) -> String {
    let v = st.wf_studio.validation.get();
    format!(
        "节点 {} · 连线 {} · 层数 {} · 关键路径 {} 层 · 连通分量 {} · 最大并发 {} · 预计链路超时 {}",
        v.stats.node_count,
        v.stats.edge_count,
        v.stats.layer_count,
        v.stats.critical_path_length,
        v.stats.components,
        v.stats.max_parallel,
        format_min_sec(v.stats.estimated_timeout_sec)
    )
}

pub(super) fn history_view(st: Store) -> View {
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
        .child(k::field_label("当前画布 vs 最近已发布版本"))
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
        .child(k::heading(
            "模板版本历史（不可变快照）",
            t::typography::SIZE_MD,
        ))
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
        .child(k::field_label("本地画布 vs 线上实例图（应用前预览）"))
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
                .child(k::heading("实例图变更历史", t::typography::SIZE_MD))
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
