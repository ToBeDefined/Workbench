use crate::state::{DesktopIntent, Store};
use crate::theme as t;
use crate::types::{AttentionItem, TaskSummary, status_label_zh};
use crate::ui_kit as k;
use crate::ui_kit::card;
use crate::ui_kit::{Metric, Paint};
use nsh_core::prelude::*;

pub fn board_view(st: Store) -> View {
    let st_win = st.clone();
    let st_ref = st.clone();
    let st_bf = st.clone();
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(k::Space::Lg.to_points())
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_col()
                        .gap(Metric::InsetCompact.points())
                        .child(k::heading("任务看板 · 全局态势与门禁审批", 15.5))
                        .child(k::text_label("所有入口殊途同归：点击任意卡片进入该任务的执行流、Diff、移动验证与上下文", 11.5, Paint::Hint.color())),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(k::Space::Md.to_points())
                        .child(k::btn_small("打开独立看板窗口 ↗", k::BtnKind::Secondary, "btn-board-window", move || {
                            st_win.dispatch(DesktopIntent::SetBoardWindowOpen(true));
                        }))
                        .child(k::btn_small("刷新看板", k::BtnKind::Secondary, "btn-refresh-board", move || {
                            st_ref.refresh_overview();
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
                    st.board_filter(),
                    move |v| st_bf.dispatch(DesktopIntent::SetBoardFilter(v)),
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
    let mut row = view().flex_row().gap(Metric::InsetField.points());
    let mut kids: Vec<AnyElement> = Vec::new();
    for (title, getter, col_sel) in cards {
        let st_s = st.clone();
        kids.push(
            card()
                .flex_1()
                .p(Metric::InsetSection.points())
                .flex_col()
                .gap(k::Space::Sm.to_points())
                .child(k::text_label(title.to_string(), 11.5, Paint::Hint.color()))
                .child(
                    text(move || k::sh(getter(&st_s.overview().get().stats).to_string()))
                        .text_size(k::Space::Xxxl.to_points())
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
        move || !st_cond.overview().get().attention.items.is_empty(),
        move || {
            let st_cnt_inner = st_cnt.clone();
            card()
                .p(px(13.0))
                .border_color(Paint::Warning.color().opacity(0.4))
                .bg(Paint::StatusSurface("warn").color())
                .flex_col()
                .gap(Metric::InsetRelaxed.points())
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::text_label(
                            "需要你的注意（Attention Inbox）",
                            13.0,
                            Paint::Warning.color(),
                        ))
                        .child(
                            text(move || {
                                k::sh(format!(
                                    "{} 项待处理",
                                    st_cnt_inner.overview().get().attention.items.len()
                                ))
                            })
                            .text_size(Metric::TypeCaption.points())
                            .text_color(Paint::Hint.color()),
                        ),
                )
                .child(each(
                    {
                        let ov = st_list.overview();
                        move || ov.get().attention.items.clone()
                    },
                    |a: &AttentionItem| a.id.clone(),
                    {
                        let st_row = st.clone();
                        move |item: ReadSignal<AttentionItem>, _| -> AnyElement {
                            attention_row(st_row.clone(), item).into_element()
                        }
                    },
                ))
                .into_element()
        },
    )
    .into_element()
}

fn is_input_bearing_attention(item: &AttentionItem) -> bool {
    item.gate_id.as_deref().is_some_and(|id| !id.is_empty())
        && workstation_desktop_core::is_input_bearing_gate_kind(&item.kind)
}

fn attention_workspace_cta_label(kind: &str) -> &'static str {
    if kind == "verify_required" {
        "前往工作区填写 →"
    } else {
        "前往工作区输入 →"
    }
}

fn attention_choices(item: &AttentionItem) -> Vec<crate::ui_copy::GateChoiceAction> {
    if item.gate_id.as_deref().is_none_or(str::is_empty) {
        return Vec::new();
    }
    let risk_class = item.risk_class.as_deref().unwrap_or("");
    let groups = crate::ui_copy::partition_gate_choices(risk_class, &item.choices, None);
    let input_bearing = is_input_bearing_attention(item);
    groups
        .immediate
        .into_iter()
        .filter(|act| {
            !input_bearing || !workstation_desktop_core::is_input_submit_choice(&item.kind, &act.id)
        })
        .map(|mut act| {
            if input_bearing && act.kind == k::BtnKind::Primary {
                act.kind = k::BtnKind::Secondary;
            }
            act
        })
        .take(3)
        .collect()
}

fn attention_row(st: Store, item: ReadSignal<AttentionItem>) -> View {
    let st_ws = st.clone();
    let st_jump = st.clone();
    let st_btns = st.clone();
    view()
        .p(Metric::InsetField.points())
        .rounded(Metric::CornerPanel.points())
        .bg(Paint::Panel.color())
        .flex_row()
        .items_center()
        .justify_between()
        .gap(k::Space::Lg.to_points())
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(Metric::InsetCompact.points())
                .child(
                    text(move || k::sh(item.get().title))
                        .text_size(Metric::TypeControl.points())
                        .text_color(Paint::Body.color())
                        .line_height(px(12.5 * 1.38)),
                )
                .child(
                    text(move || {
                        let it = item.get();
                        k::sh(crate::ui_copy::format_gate_summary(
                            &it.summary,
                            it.risk_class.as_deref().unwrap_or(""),
                        ))
                    })
                    .text_size(Metric::TypeAnnotation.points())
                    .text_color(Paint::Secondary.color())
                    .line_height(px(11.2 * 1.38)),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(k::Space::Sm.to_points())
                .child(when(
                    move || {
                        let it = item.get();
                        is_input_bearing_attention(&it)
                            && it.task_id.as_deref().is_some_and(|id| !id.is_empty())
                    },
                    move || {
                        let it0 = item.get();
                        let tid = format!(
                            "gate-{}-goto-workspace",
                            it0.gate_id.as_deref().unwrap_or("")
                        );
                        let label = attention_workspace_cta_label(&it0.kind);
                        let st_open = st_ws.clone();
                        k::btn_small(label, k::BtnKind::Primary, &tid, move || {
                            let cur = item.get();
                            if let (Some(task_id), Some(gate_id)) = (
                                cur.task_id.as_deref().filter(|s| !s.is_empty()),
                                cur.gate_id.as_deref().filter(|s| !s.is_empty()),
                            ) {
                                st_open.open_gate_in_workspace(task_id, gate_id);
                            }
                        })
                        .into_element()
                    },
                ))
                .child(each(
                    move || attention_choices(&item.get()),
                    |act: &crate::ui_copy::GateChoiceAction| act.id.clone(),
                    move |act: ReadSignal<crate::ui_copy::GateChoiceAction>, _| -> AnyElement {
                        let a0 = act.get();
                        let it0 = item.get();
                        let tid =
                            format!("gate-{}-{}", it0.gate_id.as_deref().unwrap_or(""), a0.id);
                        let st_g = st_btns.clone();
                        k::btn_small(a0.label, a0.kind, &tid, move || {
                            let cur = item.get();
                            let cid = act.get().id;
                            if let Some(gate_id) = cur.gate_id.as_deref().filter(|s| !s.is_empty())
                            {
                                st_g.resolve_gate(
                                    gate_id,
                                    &cid,
                                    cur.action_digest.as_deref().unwrap_or(""),
                                    cur.revision,
                                );
                            }
                        })
                        .into_element()
                    },
                ))
                .child(when(
                    move || {
                        let it = item.get();
                        it.task_id.as_deref().is_some_and(|id| !id.is_empty())
                            && !is_input_bearing_attention(&it)
                    },
                    move || {
                        let st_j = st_jump.clone();
                        k::btn_small("查看任务 →", k::BtnKind::Secondary, "", move || {
                            if let Some(tid) =
                                item.get().task_id.as_deref().filter(|s| !s.is_empty())
                            {
                                st_j.select_task(tid);
                            }
                        })
                        .into_element()
                    },
                )),
        )
}

fn board_task_list(st: Store) -> View {
    let st_items = st.clone();
    let st_row = st.clone();
    let st_load = st.clone();
    let st_err_c = st.clone();
    let st_err_b = st.clone();
    let st_zero_c = st.clone();
    let st_zero_b = st.clone();
    let st_filt_c = st.clone();
    let st_filt_b = st.clone();
    card().flex_1().h_full().child(
        scroll().w_full().h_full().child(
            view()
                .flex_col()
                .gap(Metric::InsetRowPlus.points())
                .p(k::Space::Lg.to_points())
                .child(when(
                    move || {
                        st_load.overview_state().get().is_loading()
                            && st_load.overview().get().missions.is_empty()
                    },
                    || k::loading_state("正在加载任务列表…", "board-loading-state").into_element(),
                ))
                .child(when(
                    move || {
                        st_err_c.overview_state().get().is_error()
                            && st_err_c.overview().get().missions.is_empty()
                    },
                    move || {
                        let msg = st_err_b
                            .overview_state()
                            .get()
                            .error_message()
                            .unwrap_or("加载失败")
                            .to_string();
                        let st_retry = st_err_b.clone();
                        k::error_state(
                            "无法加载任务看板",
                            msg,
                            "重新加载",
                            "btn-board-retry",
                            move || st_retry.refresh_overview(),
                        )
                        .into_element()
                    },
                ))
                .child(when(
                    move || {
                        !st_zero_c.overview_state().get().is_loading()
                            && !st_zero_c.overview_state().get().is_error()
                            && st_zero_c.overview().get().missions.is_empty()
                    },
                    move || {
                        let st_open = st_zero_b.clone();
                        k::empty_state_with_action(
                            "",
                            "暂无任务",
                            "点击右上角「+ 新建任务」或下方按钮派发首个 Super-agent 自主任务",
                            "+ 新建任务",
                            k::BtnKind::Secondary,
                            "btn-board-empty-new",
                            move || st_open.open_composer(),
                        )
                        .into_element()
                    },
                ))
                .child(when(
                    move || {
                        !st_filt_c.overview().get().missions.is_empty()
                            && filter_board_tasks(&st_filt_c).is_empty()
                    },
                    move || {
                        let st_reset = st_filt_b.clone();
                        k::empty_state_with_action(
                            "",
                            "当前筛选条件下没有匹配任务",
                            "尝试切换筛选状态或重置为「全部」查看所有任务",
                            "重置筛选",
                            k::BtnKind::Secondary,
                            "btn-board-reset-filter",
                            move || {
                                st_reset.dispatch(DesktopIntent::SetBoardFilter("all".to_string()))
                            },
                        )
                        .into_element()
                    },
                ))
                .child(each(
                    move || filter_board_tasks(&st_items),
                    |m: &TaskSummary| m.id.clone(),
                    move |item: ReadSignal<TaskSummary>, _| -> AnyElement {
                        board_task_row(st_row.clone(), item).into_element()
                    },
                )),
        ),
    )
}

fn filter_board_tasks(st: &Store) -> Vec<TaskSummary> {
    let f = st.board_filter().get();
    st.overview()
        .get()
        .missions
        .iter()
        .filter(|m| crate::types::task_matches_filter(&m.status, &f))
        .cloned()
        .collect()
}

fn board_task_row(st: Store, item: ReadSignal<TaskSummary>) -> nsh_base::ButtonElement {
    k::interactive_row("", move || st.select_task(&item.get().id))
        .w_full()
        .p(k::Space::Lg.to_points())
        .rounded(Metric::InsetPanel.points())
        .bg(Paint::AlternatePanel.color())
        .border(Metric::StrokeOutline.points())
        .border_color(Paint::Outline.color())
        .hover(|s| s.bg(Paint::ButtonHover.color()))
        .transition_all()
        .duration(160.0)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(k::Space::Lg.to_points())
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(k::Space::Xs.to_points())
                .child(
                    text(move || k::sh(item.get().title))
                        .text_size(Metric::TypeBody.points())
                        .text_color(Paint::Body.color())
                        .line_height(px(13.0 * 1.38)),
                )
                .child(
                    text(move || {
                        let m = item.get();
                        let st_lbl = status_label_zh(&m.status);
                        k::sh(workstation_desktop_core::mission_subtitle(
                            &m.phase_text,
                            &m.objective,
                            &st_lbl,
                            6,
                            110,
                        ))
                    })
                    .text_size(Metric::TypeAnnotation.points())
                    .text_color(Paint::Hint.color())
                    .number_of_lines(1),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(k::Space::Lg.to_points())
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
                    .text_size(Metric::TypeTimestamp.points())
                    .text_color(Paint::ActionSurface.color())
                    .font_family("SF Mono, Menlo, monospace"),
                )
                .child(
                    text(move || {
                        let m = item.get();
                        k::sh(format_board_task_meta(&m))
                    })
                    .text_size(Metric::TypeTimestamp.points())
                    .text_color(Paint::Hint.color())
                    .font_family("SF Mono, Menlo, monospace"),
                )
                .child(k::status_pill_dynamic(move || item.get().status)),
        )
}

pub(crate) fn format_board_task_meta(m: &TaskSummary) -> String {
    let spend = workstation_desktop_core::format_spend_compact(m.spent_usd, m.cost_known, 3);
    format!("#{}/{} · {}", m.attempt, m.max_attempts, spend)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_task_meta_formats_known_and_unknown_cost() {
        let known = TaskSummary {
            attempt: 2,
            max_attempts: 4,
            spent_usd: 0.125,
            cost_known: true,
            ..Default::default()
        };
        assert_eq!(format_board_task_meta(&known), "#2/4 · $0.125");

        let unknown = TaskSummary {
            attempt: 1,
            max_attempts: 3,
            spent_usd: 0.0,
            cost_known: false,
            ..Default::default()
        };
        assert_eq!(format_board_task_meta(&unknown), "#1/3 · —");
    }
}
