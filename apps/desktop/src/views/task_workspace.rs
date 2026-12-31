use crate::state::Store;
use crate::theme as t;
use crate::types::{Gate, TimelineItem};
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_base::{MarkdownOptions, text_view};
use nsh_core::prelude::*;

pub fn task_workspace(st: Store) -> View {
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .bg(t::bg())
        .child(workspace_header(st.clone()))
        .child(sub_tabs_bar(st.clone()))
        .child(gate_strip(st.clone()))
        .child(
            view()
                .flex_1()
                .h_full()
                .w_full()
                .px(px(20.0))
                .pb(px(14.0))
                .child(detail_router(st)),
        )
}

fn display_title(st: &Store) -> String {
    let l = st.ledger.get();
    if !l.task.title.is_empty() {
        return l.task.title;
    }
    let sel = st.selected_id.get();
    st.overview
        .get()
        .missions
        .into_iter()
        .find(|m| m.id == sel)
        .map(|m| m.title)
        .unwrap_or_else(|| "选择或新建一个任务".to_string())
}

fn workspace_header(st: Store) -> View {
    let st_cancel = st.clone();
    let st_diff_win = st.clone();
    let st_mob = st.clone();
    let st_title = st.clone();
    let st_cwd = st.clone();
    let st_meta = st.clone();
    let st_spill = st.clone();
    let st_mpill = st.clone();
    let st_sw_omp = st.clone();
    let st_sw_acp = st.clone();

    view()
        .w_full()
        .flex_col()
        .px(px(20.0))
        .pt(px(14.0))
        .pb(px(0.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(14.0))
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(9.0))
                                .child(
                                    text(move || k::sh(display_title(&st_title)))
                                        .text_size(px(17.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(t::text())
                                        .number_of_lines(1)
                                        .flex_shrink(1.0),
                                )
                                .child(k::status_pill_dynamic(move || {
                                    let sel = st_spill.selected_id.get();
                                    st_spill
                                        .overview
                                        .get()
                                        .missions
                                        .into_iter()
                                        .find(|m| m.id == sel)
                                        .map(|m| m.status)
                                        .unwrap_or_else(|| st_spill.ledger.get().task.status)
                                }))
                                .child(
                                    view()
                                        .px(px(8.0))
                                        .py(px(2.5))
                                        .rounded(px(6.0))
                                        .bg(t::chip_bg())
                                        .child(
                                            text(move || {
                                                let l = st_mpill.ledger.get();
                                                let mode: &str = if l.task.mode.is_empty() {
                                                    l.mode.as_str()
                                                } else {
                                                    l.task.mode.as_str()
                                                };
                                                let label = match mode {
                                                    "autonomy" => "自主闭环",
                                                    "workflow" => "工作流 DAG",
                                                    "session" => "会话模式",
                                                    other => other,
                                                };
                                                k::sh(format!(
                                                    "{} · {}",
                                                    label,
                                                    crate::timeline::driver_label(
                                                        &l.task.driver_kind
                                                    )
                                                ))
                                            })
                                            .text_size(px(10.5))
                                            .font_family("SF Mono, Menlo, monospace")
                                            .text_color(t::accent_soft()),
                                        ),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(12.0))
                                .child(
                                    text(move || {
                                        let tsk = st_cwd.ledger.get().task;
                                        k::sh(crate::timeline::truncate_chars(
                                            &tsk.effective_cwd,
                                            52,
                                        ))
                                    })
                                    .text_size(px(11.0))
                                    .font_family("SF Mono, Menlo, monospace")
                                    .text_color(t::text_muted())
                                    .number_of_lines(1),
                                )
                                .child(
                                    text(move || {
                                        let l = st_meta.ledger.get();
                                        let tsk = &l.task;
                                        let budget = l
                                            .budget
                                            .budget_usd
                                            .or(tsk.budget_usd)
                                            .map(|b| format!(" / ${b:.2}"))
                                            .unwrap_or_default();
                                        k::sh(format!(
                                            "尝试 {}/{} · ${:.3}{} · 隔离 {} · 队列 {}",
                                            l.budget.attempt.max(tsk.attempt),
                                            l.budget.max_attempts.max(tsk.max_attempts),
                                            l.budget.spent_usd.max(tsk.spent_usd),
                                            budget,
                                            tsk.isolation_mode,
                                            l.steer_queue.queued_count
                                        ))
                                    })
                                    .text_size(px(11.0))
                                    .font_family("SF Mono, Menlo, monospace")
                                    .text_color(t::text_sec())
                                    .number_of_lines(1),
                                ),
                        ),
                )
                .child(
                    view()
                        .flex_none()
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .child(k::btn_small(
                            "改动 Diff ↗",
                            k::BtnKind::Secondary,
                            "btn-task-diff-window",
                            move || {
                                st_diff_win.diff_window_open.set(true);
                            },
                        ))
                        .child(k::btn_small(
                            "移动验证",
                            k::BtnKind::Secondary,
                            "btn-task-run-mobile",
                            move || {
                                st_mob.set_detail_tab("verify");
                                st_mob.run_mobile_for_task();
                            },
                        ))
                        .child(k::btn_small(
                            "取消任务",
                            k::BtnKind::Danger,
                            "btn-cancel-task",
                            move || {
                                let tid = st_cancel.selected_id.get();
                                st_cancel.cancel_task(&tid);
                            },
                        )),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .mt(px(12.0))
                .py(px(10.0))
                .border_t(px(1.0))
                .border_color(t::hairline())
                .child(pipeline_rail(st.clone()))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(k::text_label("跨 Harness", 10.5, t::text_muted()))
                        .child(k::btn_small(
                            "切回 omp",
                            k::BtnKind::Ghost,
                            "btn-switch-omp",
                            move || {
                                st_sw_omp.switch_harness("omp-rpc");
                            },
                        ))
                        .child(k::btn_small(
                            "交给 ACP 续跑",
                            k::BtnKind::Ghost,
                            "btn-switch-acp",
                            move || {
                                st_sw_acp.switch_harness("acp");
                            },
                        )),
                ),
        )
}

fn pipeline_now(st: &Store) -> [crate::store_logic::StageState; 4] {
    let l = st.ledger.get();
    let sel = st.selected_id.get();
    let status = if !l.task.status.is_empty() {
        l.task.status.clone()
    } else {
        st.overview
            .get()
            .missions
            .into_iter()
            .find(|m| m.id == sel)
            .map(|m| m.status)
            .unwrap_or_default()
    };
    let mut hint = l.phase_text.clone();
    if let Some(g) = l.open_gates.first() {
        hint.push(' ');
        hint.push_str(&g.title);
        hint.push(' ');
        hint.push_str(&g.summary);
    }
    crate::store_logic::mission_pipeline(&status, &hint)
}

fn node_colors(
    s: crate::store_logic::StageState,
) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor, String) {
    use crate::store_logic::StageState::*;
    match s {
        Done => (
            t::ok().opacity(0.14),
            t::ok().opacity(0.5),
            t::tone_color("ok"),
            "✓".to_string(),
        ),
        Active => (t::accent(), t::accent(), t::accent_ink(), String::new()),
        Failed => (
            t::bad().opacity(0.14),
            t::bad().opacity(0.5),
            t::tone_color("bad"),
            "!".to_string(),
        ),
        Blocked => (
            t::warn().opacity(0.14),
            t::warn().opacity(0.6),
            t::warn(),
            "◆".to_string(),
        ),
        Pending => (t::sub_card(), t::border(), t::text_muted(), String::new()),
    }
}

fn pipeline_rail(st: Store) -> View {
    use crate::store_logic::{PIPELINE_STAGE_LABELS, StageState};
    let mut row = view().flex_row().items_center();
    for (i, label) in PIPELINE_STAGE_LABELS.iter().enumerate() {
        if i > 0 {
            let st_conn = st.clone();
            row = row.child(view().w(px(26.0)).h(px(2.0)).rounded_full().mx(px(8.0)).bg(
                move || {
                    if pipeline_now(&st_conn)[i - 1] == StageState::Done {
                        t::ok().opacity(0.55)
                    } else {
                        t::border()
                    }
                },
            ));
        }
        let st_nb = st.clone();
        let st_nbg = st.clone();
        let st_nt = st.clone();
        let st_ntc = st.clone();
        let st_lbl = st.clone();
        row = row.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .w(px(20.0))
                        .h(px(20.0))
                        .rounded_full()
                        .items_center()
                        .justify_center()
                        .bg(move || node_colors(pipeline_now(&st_nbg)[i]).0)
                        .border(px(1.0))
                        .border_color(move || node_colors(pipeline_now(&st_nb)[i]).1)
                        .child(
                            text(move || match pipeline_now(&st_nt)[i] {
                                StageState::Done => k::sh("✓"),
                                StageState::Failed => k::sh("!"),
                                StageState::Blocked => k::sh("◆"),
                                _ => k::sh(format!("{}", i + 1)),
                            })
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(move || node_colors(pipeline_now(&st_ntc)[i]).2),
                        ),
                )
                .child(
                    text((*label).to_string())
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || match pipeline_now(&st_lbl)[i] {
                            StageState::Active => t::accent_soft(),
                            StageState::Done => t::text_sec(),
                            StageState::Blocked => t::warn(),
                            StageState::Failed => t::tone_color("bad"),
                            StageState::Pending => t::text_muted(),
                        }),
                ),
        );
    }
    row
}

fn sub_tabs_bar(st: Store) -> View {
    let st_s = st.clone();
    let st_c = st.clone();
    let st_v = st.clone();
    let st_x = st.clone();
    let st_term = st.clone();
    let st_q = st.clone();

    view()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(20.0))
        .border_b(px(1.0))
        .border_color(t::hairline())
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(sub_tab_btn("会话与执行流", "session", "tab-session", st_s))
                .child(sub_tab_btn("代码改动 Diff", "changes", "tab-changes", st_c))
                .child(sub_tab_btn("移动端验证", "verify", "tab-verify", st_v))
                .child(sub_tab_btn("计划与上下文", "context", "tab-context", st_x))
                .child(sub_tab_btn("内嵌终端", "terminal", "tab-terminal", st_term)),
        )
        .child(
            text(move || {
                let l = st_q.ledger.get();
                let n = l.open_gates.len() + l.child_open_gates.len();
                if n > 0 {
                    k::sh(format!("◆ {n} 个门禁待裁决 · 跨标签置顶"))
                } else {
                    k::sh("跨 Harness 上下文胶囊就绪".to_string())
                }
            })
            .text_size(px(11.0))
            .text_color(t::text_muted()),
        )
}

fn sub_tab_btn(label: &str, id: &str, tid: &str, st: Store) -> nsh_base::ButtonElement {
    let st_act = st.clone();
    let st_press = st.clone();
    let id_act = id.to_string();
    let id_press = id.to_string();
    k::tab_btn(
        label.to_string(),
        move || st_act.detail_tab.get() == id_act,
        tid,
        move || st_press.set_detail_tab(&id_press),
    )
}

fn detail_router(st: Store) -> AnyElement {
    let st_session = st.clone();
    let st_changes = st.clone();
    let st_verify = st.clone();
    let st_ctx = st.clone();
    let st_term = st.clone();

    view()
        .flex_1()
        .h_full()
        .pt(px(12.0))
        .child(when(
            move || st_session.detail_tab.get() == "session",
            move || session_tab(st_session.clone()).into_element(),
        ))
        .child(when(
            move || st_changes.detail_tab.get() == "changes",
            move || changes_tab(st_changes.clone()).into_element(),
        ))
        .child(when(
            move || st_verify.detail_tab.get() == "verify",
            move || super::pool_mobile::task_verify_tab(st_verify.clone()).into_element(),
        ))
        .child(when(
            move || st_ctx.detail_tab.get() == "context",
            move || super::context_panel::context_tab(st_ctx.clone()).into_element(),
        ))
        .child(when(
            move || st_term.detail_tab.get() == "terminal",
            move || {
                super::terminal_view::terminal_panel(st_term.clone(), None, false).into_element()
            },
        ))
        .into_element()
}

fn changes_tab(st: Store) -> View {
    let st_refresh = st.clone();
    super::diff_panel::diff_panel(
        st.diff_files,
        st.diff_patch,
        st.diff_summary,
        st.diff_sel,
        st.diff_all_files,
        st.diff_layout,
        move || st_refresh.load_diff(),
        Some(|s: Store| s.diff_window_open.set(true)),
        st,
        "local-",
        true,
    )
}

fn session_tab(st: Store) -> View {
    let st_ng = st.clone();
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(10.0))
        .child(when(
            move || {
                let l = st_ng.ledger.get();
                !l.task.id.is_empty() && !l.is_git_repo
            },
            || {
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(9.0))
                    .bg(t::warn().opacity(0.10))
                    .border(px(1.0))
                    .border_color(t::warn().opacity(0.32))
                    .test_id("non-git-checkpoint-notice")
                    .child(k::text_label(
                        "当前工作区不是 Git 仓库，已禁用每轮快照与工作区回退功能",
                        11.5,
                        t::warn(),
                    ))
                    .into_element()
            },
        ))
        .child(timeline_scroll(st.clone()))
        .child(steer_composer(st))
}

fn timeline_scroll(st: Store) -> View {
    let st_items = st.clone();
    let st_row = st.clone();
    let st_hint_cond = st.clone();
    let st_live = st.clone();
    let scroll_ref = element_ref();
    let scroll_ref_eff = scroll_ref;
    let last_state = stored((String::new(), 0_usize));
    let st_eff = st.clone();

    effect(move || {
        let tid = st_eff.selected_id.get();
        let n = st_eff.timeline.get().len();
        let should_scroll = last_state.with(|cur| {
            let changed = cur.0 != tid || n > cur.1;
            *cur = (tid.clone(), n);
            changed
        });
        if should_scroll && n > 0 {
            scroll_ref_eff.scroll_to_end(true);
        }
    });

    view()
        .flex_1()
        .h_full()
        .w_full()
        .overflow_hidden()
        .child(
            scroll()
                .element_ref(&scroll_ref)
                .w_full()
                .h_full()
                .child(
                    view()
                        .flex_col()
                        .gap(px(10.0))
                        .px(px(2.0))
                        .py(px(2.0))
                        .child(each(
                            move || st_items.timeline.get(),
                            |it: &TimelineItem| format!("{}-{}", it.seq, it.ts),
                            move |item: ReadSignal<TimelineItem>, _idx: ReadSignal<usize>| -> AnyElement {
                                timeline_row(st_row.clone(), item.get()).into_element()
                            },
                        ))
                        .child(live_stream_bubble(st_live))
                        .child(when(
                            move || st_hint_cond.timeline.get().is_empty() && st_hint_cond.stream_text.get().is_empty(),
                            move || {
                                view()
                                    .py(px(30.0))
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(k::brand_tile(44.0))
                                    .child(k::text_label("Super-agent 尚未产生执行事件", 13.0, t::text_sec()))
                                    .child(k::text_label("发起任务后，Agent 输出、工具调用、独立验收与自修复过程会实时呈现在这里", 11.5, t::text_muted()))
                                    .into_element()
                            },
                        )),
                ),
        )
}

fn live_stream_bubble(st: Store) -> AnyElement {
    let st_md = st.clone();
    when(
        move || !st.stream_text.get().is_empty(),
        move || {
            view()
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .p(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            view()
                                .size(px(7.0))
                                .rounded_full()
                                .bg(t::accent())
                                .animate_pulse(),
                        )
                        .child(k::text_label("Agent 正在输出…", 11.5, t::accent_soft())),
                )
                .child(
                    text_view()
                        .w_full()
                        .markdown(move || k::some_sh(st_md.stream_text.get()))
                        .options(streaming_md_opts()),
                )
                .into_element()
        },
    )
    .into_element()
}

fn streaming_md_opts() -> MarkdownOptions {
    MarkdownOptions {
        streaming: true,
        math: false,
        ..Default::default()
    }
}

fn static_md_opts() -> MarkdownOptions {
    MarkdownOptions {
        streaming: false,
        math: false,
        ..Default::default()
    }
}

fn timeline_row(st: Store, it: TimelineItem) -> AnyElement {
    let m = motion().entering(MotionPreset::FadeInUp);

    match it.kind.as_str() {
        "user" => view()
            .w_full()
            .flex_row()
            .justify_end()
            .bind_motion(&m)
            .child(
                view()
                    .max_w(px(680.0))
                    .bg(t::accent_tint(0.12))
                    .border(px(1.0))
                    .border_color(t::accent().opacity(0.24))
                    .rounded(px(14.0))
                    .border_curve(BorderCurve::Continuous)
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_col()
                    .gap(px(5.0))
                    .child(k::text_label(it.title.clone(), 11.0, t::accent_soft()))
                    .child(
                        text(k::sh(it.text))
                            .text_size(px(13.0))
                            .line_height(px(20.0))
                            .text_color(t::text())
                            .select_text(),
                    ),
            )
            .into_element(),
        "agent" => view()
            .w_full()
            .flex_col()
            .gap(px(8.0))
            .py(px(4.0))
            .bind_motion(&m)
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .child(k::brand_tile(19.0))
                            .child(k::text_label("Agent", 11.5, t::accent_soft())),
                    )
                    .child(k::mono_label(
                        crate::timeline::format_time_hms(it.ts),
                        10.5,
                        t::text_muted(),
                    )),
            )
            .child(
                text_view()
                    .w_full()
                    .markdown(k::some_sh(it.text))
                    .options(static_md_opts()),
            )
            .into_element(),
        "tool" | "tool_err" => tool_card(it, m).into_element(),
        "checkpoint" => {
            let is_git = st.ledger.get().is_git_repo;
            let cp_opt = st.checkpoint_by_id(&it.checkpoint_id).or_else(|| {
                if it.checkpoint_id.is_empty() {
                    None
                } else {
                    Some(crate::types::Checkpoint {
                        id: it.checkpoint_id.clone(),
                        task_id: st.selected_id.get(),
                        run_id: String::new(),
                        attempt: it.attempt,
                        tree_oid: String::new(),
                        tree_hash: it.tree_hash.clone(),
                        ref_name: String::new(),
                        created_at: it.ts,
                    })
                }
            });
            let can_rewind = is_git && cp_opt.is_some();
            let cp_id_for_tid = it.checkpoint_id.clone();
            let st_rw = st.clone();
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .bg(t::sub_card())
                .border(px(1.0))
                .border_color(t::accent().opacity(0.24))
                .bind_motion(&m)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_1()
                        .child(k::pill(format!("Turn {}", it.attempt), "accent"))
                        .child(k::text_label(it.title, 12.0, t::text()))
                        .child(k::mono_label(it.text, 10.5, t::text_muted())),
                )
                .child(if can_rewind {
                    let cp_click = cp_opt.unwrap();
                    k::btn_small(
                        "回退到此快照",
                        k::BtnKind::Secondary,
                        &format!("btn-timeline-rewind-{cp_id_for_tid}"),
                        move || st_rw.request_rewind(cp_click.clone()),
                    )
                    .into_element()
                } else {
                    k::text_label("非 Git 工作区（已禁用）", 10.5, t::text_muted()).into_element()
                })
                .into_element()
        }
        "verify" | "done" | "error" | "gate" | "rewind" => {
            let tone = if it.kind == "gate" {
                "warn"
            } else {
                it.tone.as_str()
            };
            let tone_s = tone.to_string();
            let tone_t = tone_s.clone();
            let tone_b = tone_s.clone();
            let glyph = match it.kind.as_str() {
                "done" => "✓",
                "rewind" => "↺",
                "verify" if tone == "ok" => "✓",
                "verify" => "✕",
                "error" => "!",
                "gate" => "◆",
                _ => "•",
            };
            view()
                .w_full()
                .flex_row()
                .items_start()
                .gap(px(11.0))
                .p(px(11.0))
                .rounded(px(10.0))
                .bg(move || t::tone_color(&tone_b).opacity(0.06))
                .border(px(1.0))
                .border_color(t::tone_color(&tone_t).opacity(0.20))
                .bind_motion(&m)
                .child(
                    view()
                        .w(px(22.0))
                        .h(px(22.0))
                        .rounded_full()
                        .bg(t::tone_color(&tone_s).opacity(0.16))
                        .items_center()
                        .justify_center()
                        .flex_none()
                        .child(
                            text(glyph.to_string())
                                .text_size(px(11.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t::tone_color(&tone_s)),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            text(k::sh(it.title))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t::tone_color(&tone_s)),
                        )
                        .when(!it.text.is_empty(), |v| {
                            v.child(
                                text(k::sh(it.text))
                                    .text_size(px(12.0))
                                    .line_height(px(18.0))
                                    .text_color(t::text_sec())
                                    .select_text(),
                            )
                        }),
                )
                .into_element()
        }
        _ => view().into_element(),
    }
}

fn tool_card(it: TimelineItem, m: Motion) -> View {
    let running = it.state == "running";
    let failed = it.state == "failed" || it.kind == "tool_err";
    let expanded = signal(running || failed);
    let st_summary = it.text.lines().next().unwrap_or("").to_string();
    let full_text = it.text.clone();
    let title = it.title.clone();

    k::flat_card()
        .w_full()
        .overflow_hidden()
        .bg(t::sub_card())
        .border_color(if failed {
            t::bad().opacity(0.35)
        } else {
            t::hairline()
        })
        .bind_motion(&m)
        .child(
            view()
                .flex_col()
                .child(
                    k::interactive_row("", move || {
                        let e = !expanded.get();
                        expanded.set(e);
                    })
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(9.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .expanded(move || Some(expanded.get()))
                    .hover(|s| s.bg(t::hover_tint(0.025)))
                    .child(
                        text(move || if expanded.get() { "▾" } else { "▸" })
                            .text_size(px(11.5))
                            .text_color(t::text_muted())
                            .w(px(12.0)),
                    )
                    .child(tool_state_dot(running, failed))
                    .child(
                        text(k::sh(title))
                            .text_size(px(12.0))
                            .font_family("SF Mono, Menlo, monospace")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t::text())
                            .flex_none(),
                    )
                    .child(
                        text(k::sh(crate::timeline::truncate_chars(&st_summary, 100)))
                            .text_size(px(11.5))
                            .font_family("SF Mono, Menlo, monospace")
                            .text_color(t::text_muted())
                            .number_of_lines(1)
                            .flex_1(),
                    )
                    .child(k::pill(
                        if failed {
                            "失败".to_string()
                        } else if running {
                            "运行中".to_string()
                        } else {
                            "完成".to_string()
                        },
                        if failed {
                            "bad"
                        } else if running {
                            "accent"
                        } else {
                            "ok"
                        },
                    )),
                )
                .child(when(
                    move || expanded.get(),
                    move || {
                        k::well()
                            .mx(px(12.0))
                            .mb(px(10.0))
                            .p(px(11.0))
                            .child(
                                text(k::sh(full_text.as_str()))
                                    .text_size(px(11.5))
                                    .font_family("SF Mono, Menlo, monospace")
                                    .text_color(t::text_sec())
                                    .select_text(),
                            )
                            .into_element()
                    },
                )),
        )
}

fn tool_state_dot(running: bool, failed: bool) -> View {
    let d = view().size(px(7.0)).rounded_full().flex_none();
    if failed {
        d.bg(t::bad())
    } else if running {
        d.bg(t::accent()).animate_pulse()
    } else {
        d.bg(t::ok())
    }
}

fn gate_strip(st: Store) -> AnyElement {
    let st_cond = st.clone();
    when(
        move || {
            let l = st_cond.ledger.get();
            !l.open_gates.is_empty() || !l.child_open_gates.is_empty()
        },
        move || {
            let st_items = st.clone();
            let st_rows = st.clone();
            let st_child_cond = st.clone();
            let st_child_items = st.clone();
            let st_child_rows = st.clone();
            view()
                .px(px(20.0))
                .pt(px(10.0))
                .flex_col()
                .gap(px(8.0))
                .child(each(
                    move || st_items.ledger.get().open_gates,
                    |g: &Gate| g.id.clone(),
                    move |g: ReadSignal<Gate>, _| -> AnyElement {
                        gate_card(st_rows.clone(), &g.get()).into_element()
                    },
                ))
                .child(when(
                    move || !st_child_cond.ledger.get().child_open_gates.is_empty(),
                    move || {
                        let st_ci = st_child_items.clone();
                        let st_cr = st_child_rows.clone();
                        view()
                            .flex_col()
                            .gap(px(8.0))
                            .pt(px(4.0))
                            .child(
                                k::text_label(
                                    "子任务门禁 · 可直接在此裁决，无需进入子任务",
                                    11.5,
                                    t::warn(),
                                )
                                .test_id("child-gates-banner"),
                            )
                            .child(each(
                                move || st_ci.ledger.get().child_open_gates,
                                |g: &Gate| g.id.clone(),
                                move |g: ReadSignal<Gate>, _| -> AnyElement {
                                    gate_card(st_cr.clone(), &g.get()).into_element()
                                },
                            ))
                            .into_element()
                    },
                ))
        },
    )
    .into_element()
}

pub fn gate_card(st: Store, gate: &Gate) -> View {
    let g = gate.clone();
    let m = motion().entering(MotionPreset::FadeInDown);

    let risk_tone = crate::ui_copy::risk_class_tone(&g.risk_class);
    let risk_label = crate::ui_copy::risk_class_label(&g.risk_class);
    let groups =
        crate::ui_copy::partition_gate_choices(&g.risk_class, &g.choices, g.recommended.as_deref());

    let tech_open = signal(false);
    let more_open = signal(false);

    let mut immediate_btns: Vec<AnyElement> = Vec::new();
    for action in groups.immediate {
        let choice_id = action.id.clone();
        let st_b = st.clone();
        let g_id = g.id.clone();
        let digest = g.action_digest.clone();
        let rev = g.revision;
        let tid = format!("gate-{}-{}", g.id, choice_id);
        immediate_btns.push(
            k::btn(action.label, action.kind, &tid, move || {
                if st_b.busy_gate.get() == g_id {
                    return;
                }
                let note = st_b.gate_note_signal(&g_id).get();
                st_b.resolve_gate_with_note(&g_id, &choice_id, &digest, rev, &note);
            })
            .into_element(),
        );
    }

    let has_disclosure = !groups.disclosure.is_empty();
    let disclosure_actions = groups.disclosure;

    let st_badge = st.clone();
    let gid_badge = g.id.clone();
    let summary = crate::display::format_gate_summary(&g.summary, &g.risk_class);
    let show_note_input = matches!(g.kind.as_str(), "input_request" | "verify_required");
    let note_sig_field = st.gate_note_signal(&g.id);
    let note_label = if g.kind == "verify_required" {
        "补充验收命令"
    } else {
        "门禁回复内容"
    };
    let note_placeholder = if g.kind == "verify_required" {
        "每行一条，如 cargo test 或 ./verify.sh"
    } else {
        "输入回复文本（留空则使用预填内容）"
    };
    let title = if g.title.is_empty() {
        "门禁审批请求".to_string()
    } else {
        g.title.clone()
    };

    let gid_for_tech_tid = g.id.clone();
    let gid_for_tech_panel = g.id.clone();
    let gid_for_tech_body = g.id.clone();
    let rev_for_tech = g.revision;
    let digest_for_tech = g.action_digest.clone();
    let risk_for_tech = g.risk_class.clone();

    let gid_for_more_tid = g.id.clone();
    let gid_for_more_menu = g.id.clone();
    let gid_for_more_action = g.id.clone();
    let digest_for_more = g.action_digest.clone();
    let rev_for_more = g.revision;
    let st_for_more = st.clone();

    card()
        .w_full()
        .bg(t::gate_card_bg())
        .border_color(t::warn().opacity(0.36))
        .p(px(14.0))
        .flex_col()
        .gap(px(10.0))
        .bind_motion(&m)
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(k::pill(risk_label.to_string(), risk_tone))
                        .child(
                            text(k::sh(title))
                                .text_size(px(13.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t::text()),
                        ),
                )
                .child(
                    k::interactive_row(
                        &format!("gate-{gid_for_tech_tid}-tech-toggle"),
                        move || {
                            tech_open.set(!tech_open.get());
                        },
                    )
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .expanded(move || Some(tech_open.get()))
                    .hover(|s| s.bg(t::hover_tint(0.05)))
                    .child(
                        text(move || {
                            if tech_open.get() {
                                "技术详情 ▾"
                            } else {
                                "技术详情 ▸"
                            }
                        })
                        .text_size(px(11.0))
                        .text_color(t::text_muted()),
                    ),
                ),
        )
        .when(!summary.is_empty(), |v| {
            v.child(
                text(k::sh(summary))
                    .text_size(px(12.2))
                    .line_height(px(18.0))
                    .text_color(t::text_sec())
                    .select_text(),
            )
        })
        .child(when(
            move || tech_open.get(),
            move || {
                let rev_text = format!("修订版本：rev {rev_for_tech}");
                let digest_text = format!("操作摘要：{}", short_digest(&digest_for_tech));
                let meta_text = format!(
                    "门禁 ID：{gid_for_tech_body} · 风险等级：{}",
                    if risk_for_tech.is_empty() {
                        "default"
                    } else {
                        risk_for_tech.as_str()
                    }
                );
                k::well()
                    .w_full()
                    .px(px(11.0))
                    .py(px(8.0))
                    .flex_col()
                    .gap(px(4.0))
                    .test_id(&format!("gate-{gid_for_tech_panel}-tech-panel"))
                    .child(k::mono_label(rev_text, 10.8, t::text_muted()).select_text())
                    .child(k::mono_label(digest_text, 10.8, t::text_muted()).select_text())
                    .child(k::mono_label(meta_text, 10.5, t::text_muted()).select_text())
                    .into_element()
            },
        ))
        .when(show_note_input, move |v| {
            v.child(k::labeled_text_field(
                note_label,
                note_sig_field,
                note_placeholder,
                &format!("input-gate-note-{}", g.id),
                true,
                54.0,
            ))
        })
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .children(immediate_btns)
                        .child(when(
                            move || st_badge.busy_gate.get() == gid_badge,
                            || k::text_label("正在提交裁决…", 11.5, t::warn()).into_element(),
                        )),
                )
                .when(has_disclosure, move |v| {
                    v.child(
                        k::interactive_row(
                            &format!("gate-{gid_for_more_tid}-more-options"),
                            move || {
                                more_open.set(!more_open.get());
                            },
                        )
                        .px(px(11.0))
                        .py(px(6.5))
                        .rounded(px(9.0))
                        .bg(t::btn_sec())
                        .border(px(1.0))
                        .border_color(t::border())
                        .expanded(move || Some(more_open.get()))
                        .hover(|s| s.bg(t::btn_sec_hover()))
                        .child(
                            text(move || {
                                if more_open.get() {
                                    "更多授权选项 ▴"
                                } else {
                                    "更多授权选项 ▾"
                                }
                            })
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t::text_sec()),
                        ),
                    )
                }),
        )
        .when(has_disclosure, move |v| {
            v.child(when(
                move || more_open.get(),
                move || {
                    let mut rows: Vec<AnyElement> = Vec::new();
                    for action in disclosure_actions.clone() {
                        let choice_id = action.id.clone();
                        let st_m = st_for_more.clone();
                        let g_id = gid_for_more_action.clone();
                        let digest = digest_for_more.clone();
                        let rev = rev_for_more;
                        let tid = format!("gate-{}-{}", gid_for_more_action, choice_id);
                        let hint = action.scope_hint.unwrap_or("扩大当前门禁的自动授权范围");
                        rows.push(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(px(8.0))
                                .bg(t::card())
                                .border(px(1.0))
                                .border_color(t::hairline())
                                .child(
                                    view()
                                        .flex_1()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(k::text_label(action.label.clone(), 12.0, t::text()))
                                        .child(k::text_label(hint, 10.8, t::text_muted())),
                                )
                                .child(k::btn_small(action.label, action.kind, &tid, move || {
                                    if st_m.busy_gate.get() == g_id {
                                        return;
                                    }
                                    more_open.set(false);
                                    let note = st_m.gate_note_signal(&g_id).get();
                                    st_m.resolve_gate_with_note(
                                        &g_id, &choice_id, &digest, rev, &note,
                                    );
                                }))
                                .into_element(),
                        );
                    }
                    k::well()
                        .w_full()
                        .p(px(8.0))
                        .flex_col()
                        .gap(px(6.0))
                        .test_id(&format!("gate-{gid_for_more_menu}-more-menu"))
                        .child(k::text_label(
                            "更宽泛的自动授权选项（请确认影响范围后选择）",
                            11.0,
                            t::text_muted(),
                        ))
                        .children(rows)
                        .into_element()
                },
            ))
        })
}

fn short_digest(d: &str) -> String {
    if d.is_empty() {
        return "无摘要".to_string();
    }
    d.chars().take(12).collect()
}

fn steer_composer(st: Store) -> View {
    let st_send = st.clone();
    let st_m = st.clone();
    let st_s = st.clone();
    let st_i = st.clone();

    card()
        .w_full()
        .p(px(11.0))
        .bg(t::modal_bg())
        .border_color(t::modal_border())
        .rounded(px(14.0))
        .shadow_lg()
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(k::text_label("插话纠偏 / 追加需求", 11.5, t::text_sec()))
                        .child(k::select_pills(
                            &[("auto", "自动"), ("steer", "引导"), ("interrupt", "打断")],
                            st.steer_mode,
                            move |v| st_m.steer_mode.set(v),
                            "steer-mode-",
                        )),
                )
                .child(
                    text(move || {
                        let q = st_s.ledger.get().steer_queue;
                        if q.turn_in_flight {
                            k::sh(format!("Turn 进行中 · 队列 {} 条", q.queued_count))
                        } else {
                            k::sh("会话空闲 · 发送将开启新轮次".to_string())
                        }
                    })
                    .text_size(px(10.5))
                    .font_family("SF Mono, Menlo, monospace")
                    .text_color(t::text_muted()),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_end()
                .gap(px(8.0))
                .child(view().flex_1().child(k::labeled_text_field(
                    "补充指令或纠偏内容",
                    st_i.steer_text,
                    crate::ui_copy::STEER_INPUT_PLACEHOLDER,
                    "input-steer",
                    true,
                    52.0,
                )))
                .child(k::btn(
                    "发送指令",
                    k::BtnKind::Primary,
                    "btn-send-steer",
                    move || {
                        st_send.submit_steer();
                    },
                )),
        )
}
