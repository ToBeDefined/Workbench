use crate::state::{Store, now_ms};
use crate::theme as t;
use crate::types::{TaskSummary, status_label_zh};
use crate::ui_kit as k;
use nsh_core::prelude::*;

pub fn task_sidebar(st: Store) -> View {
    let header = view()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(14.0))
        .pt(px(14.0))
        .pb(px(10.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(k::heading("任务", 13.5))
                .child(
                    view()
                        .px(px(7.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(t::chip_bg())
                        .child(
                            text(move || {
                                k::sh(
                                    st.overview
                                        .get()
                                        .missions
                                        .iter()
                                        .filter(|m| m.archived_at.is_none())
                                        .count()
                                        .to_string(),
                                )
                            })
                            .text_size(px(10.5))
                            .font_family("SF Mono, Menlo, monospace")
                            .text_color(t::text_sec()),
                        ),
                ),
        )
        .child(k::kbd_hint("⌘N"));

    let search_box = view().px(px(12.0)).pb(px(8.0)).child(k::labeled_text_field(
        "搜索任务",
        st.task_search,
        "标题、目标或目录…",
        "input-task-search",
        false,
        32.0,
    ));

    let filter_row = view()
        .px(px(12.0))
        .pb(px(8.0))
        .child(filter_segmented(st.clone()));

    let st_each = st.clone();
    let st_row = st.clone();
    let st_hint = st.clone();
    let list = scroll().flex_1().w_full().child(
        view()
            .flex_col()
            .gap(px(3.0))
            .px(px(8.0))
            .py(px(4.0))
            .child(each(
                move || filter_missions(&st_each),
                |m: &TaskSummary| m.id.clone(),
                move |item: ReadSignal<TaskSummary>, _idx: ReadSignal<usize>| -> AnyElement {
                    task_row(st_row.clone(), item).into_element()
                },
            ))
            .child(when(
                move || !has_matching_mission(&st_hint),
                move || {
                    view()
                        .py(px(20.0))
                        .px(px(10.0))
                        .items_center()
                        .child(
                            text("暂无匹配任务 · 点击「新建任务」派发自主任务")
                                .text_size(px(11.2))
                                .text_color(t::text_muted())
                                .text_center(),
                        )
                        .into_element()
                },
            )),
    );

    view()
        .w(px(276.0))
        .min_w(px(276.0))
        .h_full()
        .flex_col()
        .bg(t::bg_side())
        .border_r(px(1.0))
        .border_color(t::hairline())
        .child(header)
        .child(search_box)
        .child(filter_row)
        .child(gate_focus_banner(st.clone()))
        .child(list)
        .child(utility_section(st))
}

fn mission_matches_sidebar_filter(m: &TaskSummary, q: &str, f: &str) -> bool {
    workstation_desktop_core::mission_matches_sidebar_filter(
        &m.title,
        &m.objective,
        &m.cwd,
        &m.status,
        m.archived_at.is_some(),
        q,
        f,
    )
}

pub(crate) fn has_matching_mission(st: &Store) -> bool {
    let ov = st.overview.get();
    let q = st.task_search.get().trim().to_lowercase();
    let f = st.task_filter.get();
    ov.missions
        .iter()
        .any(|m| mission_matches_sidebar_filter(m, &q, &f))
}

pub(crate) fn filter_missions(st: &Store) -> Vec<TaskSummary> {
    let ov = st.overview.get();
    let q = st.task_search.get().trim().to_lowercase();
    let f = st.task_filter.get();
    let filtered: Vec<TaskSummary> = ov
        .missions
        .iter()
        .filter(|m| mission_matches_sidebar_filter(m, &q, &f))
        .cloned()
        .collect();
    crate::store_logic::sort_missions_for_sidebar(filtered)
}

fn task_row(st: Store, item: ReadSignal<TaskSummary>) -> nsh_base::ButtonElement {
    let id_for_press = item.get().id;
    let tid = format!("task-row-{}", id_for_press);
    let st_press = st.clone();
    let st_hover = st.clone();
    let st_title_col = st.clone();
    let st_bg = st.clone();
    let st_bd = st.clone();
    let st_sel = st.clone();

    k::interactive_row(&tid, move || st_press.select_task(&id_for_press))
        .w_full()
        .flex_row()
        .items_start()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(9.5))
        .rounded(px(10.0))
        .border_curve(BorderCurve::Continuous)
        .border(px(1.0))
        .selected(move || {
            st_sel.effective_tab() == "task" && st_sel.selected_id.get() == item.get().id
        })
        .bg(move || {
            if st_bg.effective_tab() == "task" && st_bg.selected_id.get() == item.get().id {
                t::selected_row_bg()
            } else {
                t::hover_tint(0.0)
            }
        })
        .border_color(move || {
            if st_bd.effective_tab() == "task" && st_bd.selected_id.get() == item.get().id {
                t::selected_row_border()
            } else {
                t::hover_tint(0.0)
            }
        })
        .transition_all()
        .duration(160.0)
        .ease_bezier(0.23, 1.0, 0.32, 1.0)
        .hover(move |s| {
            let active =
                st_hover.effective_tab() == "task" && st_hover.selected_id.get() == item.get().id;
            if !active { s.bg(t::hover_row_bg()) } else { s }
        })
        .child(
            view()
                .w(px(14.0))
                .pt(px(3.0))
                .flex_row()
                .justify_center()
                .flex_none()
                .child(status_indicator(item)),
        )
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            text(move || k::sh(item.get().title))
                                .text_size(px(12.8))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || {
                                    let _ = (&st_title_col, &item);
                                    t::text()
                                })
                                .number_of_lines(1)
                                .flex_1(),
                        )
                        .child(row_right_meta(item)),
                )
                .child(
                    text(move || {
                        let m = item.get();
                        let lbl = status_label_zh(&m.status);
                        k::sh(workstation_desktop_core::mission_subtitle(
                            &m.phase_text,
                            &m.objective,
                            &lbl,
                            4,
                            48,
                        ))
                    })
                    .text_size(px(11.2))
                    .text_color(t::text_muted())
                    .number_of_lines(1),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    text(move || {
                                        let m = item.get();
                                        let drv = crate::timeline::driver_label(&m.driver_kind);
                                        match workstation_desktop_core::format_model_reasoning_badge(
                                            m.model.as_deref(),
                                            m.reasoning_effort.as_deref(),
                                        ) {
                                            Some(b) => k::sh(format!("{drv} · {b}")),
                                            None => k::sh(drv),
                                        }
                                    })
                                    .text_size(px(10.5))
                                    .font_family("SF Mono, Menlo, monospace")
                                    .text_color(t::driver_color()),
                                )
                                .child(when(
                                    move || item.get().pr_number.is_some(),
                                    move || {
                                        let m = item.get();
                                        let num = m.pr_number.unwrap_or(0);
                                        let label = if m.pr_provider.as_deref() == Some("gitlab") {
                                            format!("MR !{num}")
                                        } else {
                                            format!("PR #{num}")
                                        };
                                        let tone = match m.ci_status.as_deref() {
                                            Some("pass") => "ok",
                                            Some("fail") => "bad",
                                            Some("pending") => "warn",
                                            _ => "accent",
                                        };
                                        k::pill(label, tone).into_element()
                                    },
                                )),
                        )
                        .child(
                            text(move || {
                                let m = item.get();
                                k::sh(format_nav_task_meta(&m))
                            })
                            .text_size(px(10.5))
                            .font_family("SF Mono, Menlo, monospace")
                            .text_color(t::text_muted()),
                        ),
                ),
        )
}

fn status_indicator(item: ReadSignal<TaskSummary>) -> AnyElement {
    let is_gate = item.get().status == "waiting_gate";
    if is_gate {
        return view()
            .w_full()
            .items_center()
            .justify_center()
            .child(text("◆").text_size(px(10.5)).text_color(t::warn()))
            .into_element();
    }
    view()
        .pt(px(2.0))
        .w_full()
        .flex_row()
        .justify_center()
        .child(view().size(px(7.5)).rounded_full().bg(move || {
            match crate::types::status_tone(&item.get().status) {
                "accent" => t::accent(),
                "ok" => t::ok(),
                "bad" => t::bad(),
                "warn" => t::warn(),
                _ => t::text_muted(),
            }
        }))
        .into_element()
}

fn row_right_meta(item: ReadSignal<TaskSummary>) -> AnyElement {
    if item.get().status == "waiting_gate" {
        return k::pill("待审批", "warn").into_element();
    }
    text(move || k::sh(time_ago_cn(item.get().updated_at)))
        .text_size(px(10.0))
        .text_color(t::text_muted())
        .flex_none()
        .into_element()
}

pub fn time_ago_cn(ts_ms: i64) -> String {
    workstation_desktop_core::format_time_ago_cn(now_ms() as i64, ts_ms)
}

fn utility_section(st: Store) -> View {
    use workstation_desktop_core::DesktopFeature;
    let items: [(&str, &str, &str, Option<DesktopFeature>); 6] = [
        (
            "workflow_studio",
            "workflow",
            "工作流编排",
            Some(DesktopFeature::WorkflowStudio),
        ),
        ("board", "board", "任务看板", None),
        ("pool", "pool", "资源与设备", None),
        ("mr", "mr", "GitLab MR", Some(DesktopFeature::Mr)),
        ("code", "code", "代码浏览", Some(DesktopFeature::Code)),
        ("settings", "settings", "连接与设置", None),
    ];
    let mut kids: Vec<AnyElement> = Vec::new();
    kids.push(
        view()
            .px(px(12.0))
            .pt(px(8.0))
            .pb(px(4.0))
            .child(k::text_label("工具与资源", 10.5, t::text_muted()))
            .into_element(),
    );
    for (id, icon, label, required_feature) in items {
        if let Some(feature) = required_feature {
            let st_cap = st.clone();
            let st_row = st.clone();
            kids.push(
                when(
                    move || st_cap.supports_feature(feature),
                    move || button_row(st_row.clone(), id, icon, label).into_element(),
                )
                .into_element(),
            );
        } else {
            kids.push(button_row(st.clone(), id, icon, label).into_element());
        }
    }

    let st_d = st.clone();
    let st_t = st.clone();
    let st_ws_cond = st.clone();
    let st_ws_btn = st.clone();
    let win_row = view()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(10.0))
        .pt(px(6.0))
        .pb(px(3.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(k::themed_svg_icon("window", 12.0))
                .child(k::text_label("独立窗口", 10.5, t::text_muted())),
        )
        .child(
            view()
                .flex_row()
                .gap(px(4.0))
                .child(k::btn_small(
                    "Diff",
                    k::BtnKind::Ghost,
                    "btn-open-diff-window",
                    move || {
                        st_d.open_diff_window();
                    },
                ))
                .child(k::btn_small(
                    "终端",
                    k::BtnKind::Ghost,
                    "btn-open-term-window",
                    move || {
                        st_t.term_window_open.set(true);
                    },
                ))
                .child(when(
                    move || st_ws_cond.supports_feature(DesktopFeature::WorkflowStudio),
                    move || {
                        let st_ws = st_ws_btn.clone();
                        k::btn_small(
                            "编排",
                            k::BtnKind::Ghost,
                            "btn-open-studio-window",
                            move || {
                                st_ws.set_tab("workflow_studio");
                                st_ws.wf_studio.window_open.set(true);
                            },
                        )
                        .into_element()
                    },
                )),
        );

    view()
        .flex_col()
        .gap(px(1.0))
        .p(px(8.0))
        .border_t(px(1.0))
        .border_color(t::hairline())
        .children(kids)
        .child(win_row)
}

fn button_row(st: Store, id: &str, icon_name: &str, label: &str) -> nsh_base::ButtonElement {
    let st_bg = st.clone();
    let st_tx = st.clone();
    let st_sel = st.clone();
    let st_press = st.clone();
    let id_press = id.to_string();
    let id_bg = id.to_string();
    let id_tx = id.to_string();
    let id_sel = id.to_string();
    let label_s = label.to_string();
    k::interactive_row(&format!("nav-util-{}", id), move || {
        st_press.set_tab(&id_press)
    })
    .flex_row()
    .items_center()
    .gap(px(10.0))
    .px(px(10.0))
    .py(px(6.5))
    .rounded(px(8.0))
    .selected(move || st_sel.effective_tab() == id_sel)
    .bg(move || {
        if st_bg.effective_tab() == id_bg {
            t::accent_tint(0.10)
        } else {
            t::hover_tint(0.0)
        }
    })
    .hover(|s| s.bg(t::hover_tint(0.04)))
    .transition_colors()
    .duration(150.0)
    .child(k::themed_svg_icon(icon_name, 15.0).w(px(16.0)))
    .child(
        text(label_s)
            .text_size(px(12.2))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || {
                if st_tx.effective_tab() == id_tx {
                    t::accent_soft()
                } else {
                    t::text_sec()
                }
            })
            .flex_1(),
    )
}

fn gate_focus_banner(st: Store) -> AnyElement {
    let st_cond = st.clone();
    when(
        move || st_cond.overview.get().stats.open_gates > 0,
        move || {
            let st_press = st.clone();
            let st_txt = st.clone();
            let st_sub = st.clone();
            k::interactive_row("btn-focus-gates", move || {
                let next = if st_press.task_filter.get() == "gates" {
                    "all"
                } else {
                    "gates"
                };
                st_press.set_task_filter(next);
            })
            .mx(px(10.0))
            .mt(px(2.0))
            .mb(px(6.0))
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(9.0))
            .bg(t::warn().opacity(0.10))
            .border(px(1.0))
            .border_color(t::warn().opacity(0.28))
            .hover(|s| {
                s.bg(t::warn().opacity(0.17))
                    .border_color(t::warn().opacity(0.45))
            })
            .transition_colors()
            .duration(150.0)
            .child(
                text(move || {
                    let n = st_txt.overview.get().stats.open_gates;
                    let action = if st_sub.task_filter.get() == "gates" {
                        "显示全部"
                    } else {
                        "一键聚焦"
                    };
                    k::sh(format!("◆ {n} 个门禁待你裁决 · {action}"))
                })
                .text_size(px(11.2))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t::warn()),
            )
            .into_element()
        },
    )
    .into_element()
}

fn filter_segmented(st: Store) -> View {
    let selected = st.task_filter;
    let overview = st.overview;
    let mut row = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(t::track_bg())
        .border(px(1.0))
        .border_color(t::hairline());
    for (v, l) in [
        ("all", "全部"),
        ("gates", "待审批"),
        ("active", "进行中"),
        ("archived", "已归档"),
    ] {
        let v_bg = v.to_string();
        let v_tx = v.to_string();
        let v_sel = v.to_string();
        let v_cb = v.to_string();
        let sel_bg = selected;
        let sel_tx = selected;
        let sel_a11y = selected;
        let st_cb = st.clone();
        let mut btn = nsh_base::button()
            .flex_1()
            .flex_row()
            .justify_center()
            .items_center()
            .gap(px(4.0))
            .py(px(5.0))
            .rounded(px(7.5))
            .cursor_pointer()
            .selected(move || sel_a11y.get() == v_sel)
            .bg(move || {
                if sel_bg.get() == v_bg {
                    t::seg_active()
                } else {
                    t::hover_tint(0.0)
                }
            })
            .transition_all()
            .duration(150.0)
            .focus_visible(|s| {
                s.ring(px(2.0))
                    .ring_color(t::focus_ring())
                    .border_color(t::focus_ring())
            })
            .on_press(move || st_cb.set_task_filter(&v_cb))
            .test_id(&format!("filter-task-{v}"))
            .child(
                text(l.to_string())
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || {
                        if sel_tx.get() == v_tx {
                            t::accent_soft()
                        } else {
                            t::text_muted()
                        }
                    }),
            );
        if v == "gates" {
            btn = btn.child(when(
                move || overview.get().stats.open_gates > 0,
                move || {
                    view()
                        .test_id("badge-filter-gates")
                        .px(px(5.0))
                        .py(px(0.5))
                        .rounded_full()
                        .bg(t::warn().opacity(0.18))
                        .child(
                            text(move || k::sh(overview.get().stats.open_gates.to_string()))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .font_family("SF Mono, Menlo, monospace")
                                .text_color(t::warn()),
                        )
                        .into_element()
                },
            ));
        }
        row = row.child(btn);
    }
    row
}

pub(crate) fn format_nav_task_meta(m: &TaskSummary) -> String {
    let spend = workstation_desktop_core::format_spend_compact(m.spent_usd, m.cost_known, 2);
    format!("#{}/{} · {}", m.attempt, m.max_attempts, spend)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nav_task_meta_formats_known_and_unknown_cost() {
        let known = TaskSummary {
            attempt: 2,
            max_attempts: 4,
            spent_usd: 0.35,
            cost_known: true,
            ..Default::default()
        };
        assert_eq!(format_nav_task_meta(&known), "#2/4 · $0.35");

        let unknown = TaskSummary {
            attempt: 1,
            max_attempts: 3,
            spent_usd: 0.0,
            cost_known: false,
            ..Default::default()
        };
        assert_eq!(format_nav_task_meta(&unknown), "#1/3 · —");
    }
}
