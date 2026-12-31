use crate::state::Store;
use crate::theme as t;
use crate::types::{AttentionItem, TaskSummary, status_label_zh, status_tone};
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_core::prelude::*;

pub fn board_view(st: Store) -> View {
    let st_win = st.clone();
    let st_ref = st.clone();
    let st_new = st.clone();
    let st_bf = st.clone();
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_col()
                        .gap(px(3.0))
                        .child(k::heading("任务看板 · 全局态势与门禁审批", 15.5))
                        .child(k::text_label("所有入口殊途同归：点击任意卡片进入该任务的执行流、Diff、移动验证与上下文", 11.5, t::text_muted())),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(k::btn_small("打开独立看板窗口 ↗", k::BtnKind::Secondary, "btn-board-window", move || {
                            st_win.board_window_open.set(true);
                        }))
                        .child(k::btn_small("刷新看板", k::BtnKind::Secondary, "btn-refresh-board", move || {
                            st_ref.refresh_overview();
                        }))
                        .child(k::btn("+ 派发新任务", k::BtnKind::Primary, "btn-board-new-task", move || {
                            st_new.open_composer();
                        })),
                ),
        )
        .child(stat_cards_row(st.clone()))
        .child(attention_section(st.clone()))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(k::heading("任务列表", 13.5))
                .child(k::select_pills(
                    &[("all", "全部"), ("active", "进行中"), ("gates", "待审批"), ("done", "已完成"), ("failed", "失败")],
                    st.board_filter,
                    move |v| st_bf.board_filter.set(v),
                    "board-filter-",
                )),
        )
        .child(board_task_list(st))
}

fn stat_cards_row(st: Store) -> View {
    type StatCardSpec<'a> = (
        &'a str,
        fn(&crate::types::OverviewStats) -> i64,
        fn(&crate::theme::Palette) -> u32,
    );
    let cards: [StatCardSpec<'_>; 4] = [
        ("进行中任务", |s| s.active_tasks, |p| p.accent_soft),
        ("待裁决门禁", |s| s.open_gates, |p| p.warn),
        ("已完成交付", |s| s.done_tasks, |p| p.ok_soft),
        (
            "失败/需关注",
            |s| s.failed_tasks.max(s.attention_count),
            |p| p.bad_soft,
        ),
    ];
    let mut row = view().flex_row().gap(px(10.0));
    let mut kids: Vec<AnyElement> = Vec::new();
    for (title, getter, col_sel) in cards {
        let st_s = st.clone();
        kids.push(
            card()
                .flex_1()
                .p(px(14.0))
                .flex_col()
                .gap(px(6.0))
                .child(k::text_label(title.to_string(), 11.5, t::text_muted()))
                .child(
                    text(move || k::sh(getter(&st_s.overview.get().stats).to_string()))
                        .text_size(px(24.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t::ac(col_sel(&t::current()))),
                )
                .into_element(),
        );
    }
    row = row.children(kids);
    row
}

fn attention_section(st: Store) -> AnyElement {
    let st_cond = st.clone();
    let st_list = st.clone();
    let st_cnt = st.clone();
    when(
        move || !st_cond.overview.get().attention.items.is_empty(),
        move || {
            let st_cnt_inner = st_cnt.clone();
            card()
                .p(px(13.0))
                .border_color(t::warn().opacity(0.4))
                .bg(t::tone_bg("warn"))
                .flex_col()
                .gap(px(9.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::text_label(
                            "需要你的注意（Attention Inbox）",
                            13.0,
                            t::warn(),
                        ))
                        .child(
                            text(move || {
                                k::sh(format!(
                                    "{} 项待处理",
                                    st_cnt_inner.overview.get().attention.items.len()
                                ))
                            })
                            .text_size(px(11.0))
                            .text_color(t::text_muted()),
                        ),
                )
                .child(each(
                    move || st_list.overview.get().attention.items,
                    |a: &AttentionItem| a.id.clone(),
                    {
                        let st_row = st.clone();
                        move |item: ReadSignal<AttentionItem>, _| -> AnyElement {
                            attention_row(st_row.clone(), item.get()).into_element()
                        }
                    },
                ))
                .into_element()
        },
    )
    .into_element()
}

fn attention_row(st: Store, item: AttentionItem) -> View {
    let st_jump = st.clone();
    let tid_jump = item.task_id.clone();
    let mut row = view()
        .p(px(10.0))
        .rounded(px(10.0))
        .bg(t::card())
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0));

    row = row.child(
        view()
            .flex_1()
            .flex_col()
            .gap(px(3.0))
            .child(k::text_label(item.title.clone(), 12.5, t::text()))
            .child(k::text_label(item.summary.clone(), 11.2, t::text_sec())),
    );

    let mut right: Vec<AnyElement> = Vec::new();
    if !item.gate_id.is_empty() {
        let mut choices = item.choices.clone();
        if choices.is_empty() {
            choices = vec![crate::types::GateChoice {
                id: "allow".into(),
                label: "批准".into(),
            }];
        }
        for (i, ch) in choices.iter().take(3).enumerate() {
            let cid = ch.id.clone();
            let lbl = if ch.label.is_empty() {
                ch.id.clone()
            } else {
                ch.label.clone()
            };
            let kind = if lbl.contains('拒') {
                k::BtnKind::Danger
            } else if i == 0 {
                k::BtnKind::Ok
            } else {
                k::BtnKind::Secondary
            };
            let st_g = st.clone();
            let gid = item.gate_id.clone();
            let digest = item.action_digest.clone();
            let rev = item.revision;
            right.push(
                k::btn_small(lbl, kind, "", move || {
                    st_g.resolve_gate(&gid, &cid, &digest, rev)
                })
                .into_element(),
            );
        }
    }
    if !tid_jump.is_empty() {
        right.push(
            k::btn_small("查看任务 →", k::BtnKind::Secondary, "", move || {
                st_jump.select_task(&tid_jump)
            })
            .into_element(),
        );
    }
    row.child(
        view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .children(right),
    )
}

fn board_task_list(st: Store) -> View {
    let st_items = st.clone();
    let st_row = st.clone();
    card()
        .flex_1()
        .h_full()
        .child(
            scroll()
                .w_full()
                .h_full()
                .child(view().flex_col().gap(px(7.0)).p(px(12.0)).child(each(
                    move || filter_board_tasks(&st_items),
                    |m: &TaskSummary| m.id.clone(),
                    move |item: ReadSignal<TaskSummary>, _| -> AnyElement {
                        board_task_row(st_row.clone(), &item.get()).into_element()
                    },
                ))),
        )
}

fn filter_board_tasks(st: &Store) -> Vec<TaskSummary> {
    let f = st.board_filter.get();
    st.overview
        .get()
        .missions
        .into_iter()
        .filter(|m| match f.as_str() {
            "active" => matches!(
                m.status.as_str(),
                "running" | "repairing" | "verifying" | "ready"
            ),
            "gates" => m.status == "waiting_gate",
            "done" => matches!(m.status.as_str(), "done" | "succeeded" | "completed"),
            "failed" => matches!(m.status.as_str(), "failed" | "cancelled" | "canceled"),
            _ => true,
        })
        .collect()
}

fn board_task_row(st: Store, m: &TaskSummary) -> nsh_base::ButtonElement {
    let id_jump = m.id.clone();
    let tone = status_tone(&m.status);
    let status_text = status_label_zh(&m.status);
    let driver = crate::timeline::driver_label(&m.driver_kind);
    let st_lbl = status_label_zh(&m.status);
    let phase =
        if !m.phase_text.is_empty() && m.phase_text != st_lbl && m.phase_text.chars().count() > 6 {
            m.phase_text.clone()
        } else {
            m.objective.clone()
        };

    k::interactive_row("", move || st.select_task(&id_jump))
        .w_full()
        .p(px(12.0))
        .rounded(px(11.0))
        .bg(t::card_alt())
        .border(px(1.0))
        .border_color(t::border())
        .hover(|s| s.bg(t::btn_sec_hover()))
        .transition_all()
        .duration(160.0)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(px(4.0))
                .child(k::text_label(m.title.clone(), 13.0, t::text()))
                .child(
                    text(k::sh(crate::timeline::truncate_chars(&phase, 110)))
                        .text_size(px(11.2))
                        .text_color(t::text_muted())
                        .number_of_lines(1),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(k::mono_label(driver, 10.8, t::accent_soft()))
                .child(k::mono_label(
                    format!("#{}/{} · ${:.3}", m.attempt, m.max_attempts, m.spent_usd),
                    10.8,
                    t::text_muted(),
                ))
                .child(k::pill(status_text, tone)),
        )
}
