use crate::state::{Store, now_ms};
use crate::theme as t;
use crate::types::{TaskSummary, status_label_zh, status_tone};
use crate::ui_kit as k;
use nsh_core::prelude::*;

pub fn task_sidebar(st: Store) -> View {
    let st_plus = st.clone();
    let st_badge = st.clone();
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
                .child(k::heading("任务", 14.0))
                .child(k::pill(
                    move || k::sh(st_badge.overview.get().missions.len().to_string()),
                    "accent",
                )),
        )
        .child(k::btn_small(
            "+ 新建任务",
            k::BtnKind::Primary,
            "btn-new-task",
            move || {
                st_plus.open_composer();
            },
        ));

    let search_box = view().px(px(12.0)).pb(px(8.0)).child(k::text_field(
        st.task_search,
        "搜索任务标题 / 目标 / 目录…",
        "input-task-search",
        false,
        34.0,
    ));

    let st_filter = st.clone();
    let filter_row = view()
        .px(px(12.0))
        .pb(px(10.0))
        .border_b(px(1.0))
        .border_color(t::border())
        .child(k::select_pills(
            &[("all", "全部"), ("gates", "待审批"), ("active", "进行中")],
            st_filter.task_filter,
            move |v| st_filter.task_filter.set(v),
            "filter-task-",
        ));

    let st_each = st.clone();
    let st_row = st.clone();
    let st_hint = st.clone();
    let list = scroll().flex_1().w_full().child(
        view()
            .flex_col()
            .gap(px(4.0))
            .p(px(8.0))
            .child(each(
                move || filter_missions(&st_each),
                |m: &TaskSummary| m.id.clone(),
                move |item: ReadSignal<TaskSummary>, _idx: ReadSignal<usize>| -> AnyElement {
                    task_row(st_row.clone(), item).into_element()
                },
            ))
            .child(when(
                move || filter_missions(&st_hint).is_empty(),
                move || {
                    view()
                        .py(px(18.0))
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
        .w(px(272.0))
        .min_w(px(272.0))
        .h_full()
        .flex_col()
        .bg(t::bg_side())
        .border_r(px(1.0))
        .border_color(t::border())
        .child(header)
        .child(search_box)
        .child(filter_row)
        .child(gate_focus_banner(st.clone()))
        .child(list)
        .child(utility_section(st))
}

fn filter_missions(st: &Store) -> Vec<TaskSummary> {
    let ov = st.overview.get();
    let q = st.task_search.get().trim().to_lowercase();
    let f = st.task_filter.get();
    let filtered: Vec<TaskSummary> = ov
        .missions
        .into_iter()
        .filter(|m| {
            let ok_q = q.is_empty()
                || m.title.to_lowercase().contains(&q)
                || m.objective.to_lowercase().contains(&q)
                || m.cwd.to_lowercase().contains(&q);
            let ok_f = match f.as_str() {
                "gates" => m.status == "waiting_gate",
                "active" => matches!(
                    m.status.as_str(),
                    "running" | "repairing" | "verifying" | "waiting_gate" | "ready"
                ),
                _ => true,
            };
            ok_q && ok_f
        })
        .collect();
    crate::store_logic::sort_missions_for_sidebar(filtered)
}

fn task_row(st: Store, item: ReadSignal<TaskSummary>) -> View {
    let id_for_press = item.get().id;
    let st_sel = st.clone();
    let st_bg = st.clone();
    let st_border = st.clone();
    let st_hover = st.clone();
    let st_dot = item;
    let st_title = item;
    let st_status = item;
    let st_phase = item;
    let st_driver = item;
    let st_meta = item;

    view()
        .w_full()
        .flex_col()
        .gap(px(5.0))
        .px(px(11.0))
        .py(px(10.0))
        .rounded(px(11.0))
        .border_curve(BorderCurve::Continuous)
        .cursor_pointer()
        .bg(move || {
            if st_bg.selected_id.get() == st_dot.get().id {
                t::ac(0x1E2A47)
            } else {
                t::ac(0xFFFFFF).opacity(0.0)
            }
        })
        .border(px(1.0))
        .border_color(move || {
            if st_border.selected_id.get() == st_dot.get().id {
                t::ac(0x4F5D99).opacity(0.65)
            } else {
                t::ac(0xFFFFFF).opacity(0.0)
            }
        })
        .transition_all()
        .duration(170.0)
        .ease_bezier(0.23, 1.0, 0.32, 1.0)
        .hover(move |s| {
            if st_hover.selected_id.get() != st_dot.get().id {
                s.bg(t::ac(0xFFFFFF).opacity(0.04))
            } else {
                s
            }
        })
        .on_press(move || st_sel.select_task(&id_for_press))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(status_dot(move || status_tone(&st_dot.get().status)))
                .child(
                    text(move || k::sh(st_title.get().title))
                        .text_size(px(12.8))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t::text())
                        .number_of_lines(1)
                        .flex_1(),
                )
                .child(k::status_pill_dynamic(move || st_status.get().status)),
        )
        .child(
            text(move || {
                let m = st_phase.get();
                let lbl = status_label_zh(&m.status);
                let p = if !m.phase_text.is_empty()
                    && m.phase_text != lbl
                    && m.phase_text.chars().count() > 6
                {
                    m.phase_text.clone()
                } else {
                    m.objective
                };
                k::sh(crate::timeline::truncate_chars(&p, 58))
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
                .child(
                    text(move || {
                        k::sh(crate::timeline::driver_label(&st_driver.get().driver_kind))
                    })
                    .text_size(px(10.5))
                    .font_family("Menlo, monospace")
                    .text_color(t::accent_soft()),
                )
                .child(
                    text(move || {
                        let m = st_meta.get();
                        k::sh(format!(
                            "#{}/{} · ${:.2}",
                            m.attempt, m.max_attempts, m.spent_usd
                        ))
                    })
                    .text_size(px(10.5))
                    .text_color(t::text_muted()),
                ),
        )
}

fn status_dot(tone_fn: impl Fn() -> &'static str + 'static) -> View {
    let tone_fn = std::rc::Rc::new(tone_fn);
    let tone_bg = tone_fn.clone();
    view()
        .size(px(8.0))
        .rounded_full()
        .bg(move || t::tone_color(tone_bg()))
        .flex_none()
        .transition_colors()
        .duration(200.0)
}

fn utility_section(st: Store) -> View {
    let items: [(&str, &str, &str); 5] = [
        ("board", "board", "任务看板"),
        ("pool", "pool", "资源与设备"),
        ("mr", "mr", "GitLab MR"),
        ("code", "code", "代码浏览"),
        ("settings", "settings", "连接与设置"),
    ];
    let mut kids: Vec<AnyElement> = Vec::new();
    for (id, icon, label) in items {
        kids.push(button_row(st.clone(), id, icon, label).into_element());
    }

    let st_d = st.clone();
    let st_t = st.clone();
    let win_row = view()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(8.0))
        .pt(px(6.0))
        .pb(px(2.0))
        .child(k::text_label("独立窗口", 10.5, t::text_muted()))
        .child(
            view()
                .flex_row()
                .gap(px(4.0))
                .child(k::btn_small(
                    "Diff",
                    k::BtnKind::Ghost,
                    "btn-open-diff-window",
                    move || {
                        st_d.diff_window_open.set(true);
                    },
                ))
                .child(k::btn_small(
                    "终端",
                    k::BtnKind::Ghost,
                    "btn-open-term-window",
                    move || {
                        st_t.term_window_open.set(true);
                    },
                )),
        );

    view()
        .flex_col()
        .gap(px(2.0))
        .p(px(8.0))
        .border_t(px(1.0))
        .border_color(t::border())
        .children(kids)
        .child(win_row)
}

fn button_row(st: Store, id: &str, icon_name: &str, label: &str) -> View {
    let st_bg = st.clone();
    let st_press = st.clone();
    let id_press = id.to_string();
    let id_bg = id.to_string();
    let icon_svg = k::icon_paths(icon_name, "#818CF8");
    let label_s = label.to_string();
    view()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(9.0))
        .cursor_pointer()
        .bg(move || {
            if st_bg.active_tab.get() == id_bg {
                t::ac(0x222D48)
            } else {
                t::ac(0xFFFFFF).opacity(0.0)
            }
        })
        .hover(|s| s.bg(t::ac(0xFFFFFF).opacity(0.05)))
        .transition_colors()
        .duration(150.0)
        .on_press(move || st_press.set_tab(&id_press))
        .child(k::svg_icon(&icon_svg, 15.0).w(px(16.0)))
        .child(
            text(label_s)
                .text_size(px(12.2))
                .text_color(t::text_sec())
                .flex_1(),
        )
}

pub fn time_ago_cn(ts_ms: i64) -> String {
    let now = now_ms() as i64;
    let diff = ((now - ts_ms).max(0)) / 1000;
    if diff < 60 {
        "刚刚".to_string()
    } else if diff < 3600 {
        format!("{} 分钟前", diff / 60)
    } else if diff < 86400 {
        format!("{} 小时前", diff / 3600)
    } else {
        format!("{} 天前", diff / 86400)
    }
}

fn gate_focus_banner(st: Store) -> AnyElement {
    let st_cond = st.clone();
    when(
        move || st_cond.overview.get().stats.open_gates > 0,
        move || {
            let st_press = st.clone();
            let st_txt = st.clone();
            let st_sub = st.clone();
            view()
                .mx(px(10.0))
                .mt(px(8.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(9.0))
                .bg(t::warn().opacity(0.10))
                .border(px(1.0))
                .border_color(t::warn().opacity(0.32))
                .cursor_pointer()
                .hover(|s| s.bg(t::warn().opacity(0.16)))
                .transition_colors()
                .duration(150.0)
                .on_press(move || {
                    let next = if st_press.task_filter.get() == "gates" {
                        "all"
                    } else {
                        "gates"
                    };
                    st_press.task_filter.set(next.to_string());
                })
                .test_id("btn-focus-gates")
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
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t::warn()),
                )
                .into_element()
        },
    )
    .into_element()
}
