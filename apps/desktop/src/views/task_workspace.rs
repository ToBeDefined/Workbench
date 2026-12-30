use crate::state::Store;
use crate::theme as t;
use crate::types::{Gate, GateChoice, TimelineItem};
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
                .px(px(14.0))
                .pb(px(12.0))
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

    card()
        .mx(px(14.0))
        .mt(px(10.0))
        .mb(px(8.0))
        .px(px(16.0))
        .py(px(12.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(px(5.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            text(move || k::sh(display_title(&st_title)))
                                .text_size(px(15.0))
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
                                .py(px(2.0))
                                .rounded_full()
                                .bg(t::ac(0x1E2A44))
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
                                            crate::timeline::driver_label(&l.task.driver_kind)
                                        ))
                                    })
                                    .text_size(px(10.5))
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
                                k::sh(crate::timeline::truncate_chars(&tsk.effective_cwd, 52))
                            })
                            .text_size(px(11.0))
                            .font_family("Menlo, monospace")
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
                                    "尝试 #{}/{} · ${:.3}{} · 隔离 {} · 队列 {}",
                                    l.budget.attempt.max(tsk.attempt),
                                    l.budget.max_attempts.max(tsk.max_attempts),
                                    l.budget.spent_usd.max(tsk.spent_usd),
                                    budget,
                                    tsk.isolation_mode,
                                    l.steer_queue.queued_count
                                ))
                            })
                            .text_size(px(11.0))
                            .text_color(t::text_sec())
                            .number_of_lines(1),
                        ),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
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
        )
}

fn sub_tabs_bar(st: Store) -> View {
    let st_s = st.clone();
    let st_c = st.clone();
    let st_v = st.clone();
    let st_x = st.clone();
    let st_term = st.clone();
    let st_switch_omp = st.clone();
    let st_switch_acp = st.clone();
    let st_q = st.clone();

    view()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(16.0))
        .pb(px(10.0))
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
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    text(move || {
                        let n = st_q.ledger.get().open_gates.len();
                        if n > 0 {
                            k::sh(format!("{n} 个门禁待裁决"))
                        } else {
                            k::sh("跨 Harness 上下文胶囊就绪".to_string())
                        }
                    })
                    .text_size(px(11.0))
                    .text_color(t::text_muted()),
                )
                .child(k::btn_small(
                    "切回 omp",
                    k::BtnKind::Ghost,
                    "btn-switch-omp",
                    move || {
                        st_switch_omp.switch_harness("omp-rpc");
                    },
                ))
                .child(k::btn_small(
                    "交给 ACP 续跑",
                    k::BtnKind::Ghost,
                    "btn-switch-acp",
                    move || {
                        st_switch_acp.switch_harness("acp");
                    },
                )),
        )
}

fn sub_tab_btn(label: &str, id: &str, tid: &str, st: Store) -> View {
    let st_bg = st.clone();
    let st_bd = st.clone();
    let st_press = st.clone();
    let id_press = id.to_string();
    let id_bg = id.to_string();
    let id_bd = id.to_string();
    view()
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(9.0))
        .cursor_pointer()
        .bg(move || {
            if st_bg.detail_tab.get() == id_bg {
                t::ac(0x243156)
            } else {
                t::ac(0xFFFFFF).opacity(0.0)
            }
        })
        .border(px(1.0))
        .border_color(move || {
            if st_bd.detail_tab.get() == id_bd {
                t::ac(0x4E5FA6)
            } else {
                t::ac(0xFFFFFF).opacity(0.0)
            }
        })
        .transition_all()
        .duration(160.0)
        .hover(|s| s.opacity(0.88))
        .on_press(move || st_press.set_detail_tab(&id_press))
        .test_id(tid)
        .child(
            text(label.to_string())
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t::text_sec()),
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
    )
}

fn session_tab(st: Store) -> View {
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(10.0))
        .child(timeline_scroll(st.clone()))
        .child(steer_composer(st))
}

fn timeline_scroll(st: Store) -> View {
    let st_items = st.clone();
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

    card()
        .flex_1()
        .h_full()
        .w_full()
        .bg(t::ac(0x0D131E))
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
                        .p(px(16.0))
                        .child(each(
                            move || st_items.timeline.get(),
                            |it: &TimelineItem| format!("{}-{}", it.seq, it.ts),
                            move |item: ReadSignal<TimelineItem>, _idx: ReadSignal<usize>| -> AnyElement {
                                timeline_row(item.get()).into_element()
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
                                    .child(k::text_label("◌", 28.0, t::accent_soft()))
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
            card()
                .p(px(13.0))
                .border_color(t::accent().opacity(0.4))
                .child(
                    view()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    view()
                                        .size(px(8.0))
                                        .rounded_full()
                                        .bg(t::accent_soft())
                                        .animate_pulse(),
                                )
                                .child(k::text_label("Agent 正在输出…", 11.5, t::accent_soft())),
                        )
                        .child(
                            text_view()
                                .w_full()
                                .markdown(move || k::some_sh(st_md.stream_text.get()))
                                .options(streaming_md_opts()),
                        ),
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

fn timeline_row(it: TimelineItem) -> AnyElement {
    let m = motion().entering(MotionPreset::FadeInUp);

    match it.kind.as_str() {
        "user" => view()
            .w_full()
            .flex_row()
            .justify_end()
            .bind_motion(&m)
            .child(
                view()
                    .max_w(px(760.0))
                    .bg(t::ac(0x1D2A4A))
                    .border(px(1.0))
                    .border_color(t::ac(0x3B5296).opacity(0.55))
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
                            .text_color(t::text())
                            .select_text(),
                    ),
            )
            .into_element(),
        "agent" => card()
            .w_full()
            .p(px(14.0))
            .border_color(t::ac(0x2B3A5E))
            .bind_motion(&m)
            .child(
                view()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(k::text_label("✦ Agent", 12.0, t::accent_soft()))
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
                    ),
            )
            .into_element(),
        "tool" | "tool_err" => tool_card(it, m).into_element(),
        "verify" | "done" | "error" | "gate" => {
            let tone = if it.kind == "gate" {
                "warn"
            } else {
                it.tone.as_str()
            };
            let tone_s = tone.to_string();
            let tone_t = tone_s.clone();
            let glyph = match it.kind.as_str() {
                "done" => "✓",
                "verify" if tone == "ok" => "✓",
                "verify" => "✕",
                "error" => "!",
                "gate" => "◆",
                _ => "•",
            };
            card()
                .w_full()
                .flex_row()
                .items_start()
                .gap(px(11.0))
                .p(px(12.0))
                .bg(t::tone_bg(&tone_s))
                .border_color(t::tone_color(&tone_t).opacity(0.3))
                .bind_motion(&m)
                .child(
                    view()
                        .w(px(4.0))
                        .min_h(px(30.0))
                        .rounded_full()
                        .bg(t::tone_color(&tone_s))
                        .flex_none(),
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
                                .gap(px(7.0))
                                .child(k::text_label(glyph, 12.5, t::tone_color(&tone_s)))
                                .child(
                                    text(k::sh(it.title))
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t::tone_color(&tone_s)),
                                ),
                        )
                        .when(!it.text.is_empty(), |v| {
                            v.child(
                                text(k::sh(it.text))
                                    .text_size(px(12.0))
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

    card()
        .w_full()
        .overflow_hidden()
        .border_color(if failed {
            t::bad().opacity(0.4)
        } else {
            t::border()
        })
        .bind_motion(&m)
        .child(
            view()
                .flex_col()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(9.0))
                        .px(px(12.0))
                        .py(px(9.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(t::ac(0xFFFFFF).opacity(0.03)))
                        .on_press(move || {
                            let e = !expanded.get();
                            expanded.set(e);
                        })
                        .child(
                            text(move || if expanded.get() { "▾" } else { "▸" })
                                .text_size(px(12.0))
                                .text_color(t::text_muted())
                                .w(px(14.0)),
                        )
                        .child(tool_state_dot(running, failed))
                        .child(
                            text(k::sh(title))
                                .text_size(px(12.0))
                                .font_family("Menlo, monospace")
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t::text())
                                .flex_none(),
                        )
                        .child(
                            text(k::sh(crate::timeline::truncate_chars(&st_summary, 95)))
                                .text_size(px(11.5))
                                .font_family("Menlo, monospace")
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
                        view()
                            .mx(px(12.0))
                            .mb(px(10.0))
                            .p(px(11.0))
                            .rounded(px(8.0))
                            .bg(t::ac(0x080C14))
                            .border(px(1.0))
                            .border_color(t::border())
                            .child(
                                text(k::sh(full_text.as_str()))
                                    .text_size(px(11.5))
                                    .font_family("Menlo, SF Mono, monospace")
                                    .text_color(t::ac(0xC8D6F2))
                                    .select_text(),
                            )
                            .into_element()
                    },
                )),
        )
}

fn tool_state_dot(running: bool, failed: bool) -> View {
    let d = view().size(px(8.0)).rounded_full().flex_none();
    if failed {
        d.bg(t::bad())
    } else if running {
        d.bg(t::accent_soft()).animate_pulse()
    } else {
        d.bg(t::ok())
    }
}

fn gate_strip(st: Store) -> AnyElement {
    let st_cond = st.clone();
    when(
        move || !st_cond.ledger.get().open_gates.is_empty(),
        move || {
            let st_items = st.clone();
            let st_rows = st.clone();
            view()
                .px(px(16.0))
                .pb(px(8.0))
                .flex_col()
                .gap(px(8.0))
                .child(each(
                    move || st_items.ledger.get().open_gates,
                    |g: &Gate| g.id.clone(),
                    move |g: ReadSignal<Gate>, _| -> AnyElement {
                        gate_card(st_rows.clone(), &g.get()).into_element()
                    },
                ))
        },
    )
    .into_element()
}

pub fn gate_card(st: Store, gate: &Gate) -> View {
    let g = gate.clone();
    let m = motion().entering(MotionPreset::FadeInDown);

    let risk_tone = match g.risk_class.as_str() {
        "high" | "critical" => "bad",
        "medium" => "warn",
        _ => "accent",
    };
    let risk_label = match g.risk_class.as_str() {
        "high" => "高风险操作",
        "critical" => "严重风险操作",
        "medium" => "中风险操作",
        _ => "需要人工审批",
    };

    let mut choices = g.choices.clone();
    if choices.is_empty() {
        choices = vec![
            GateChoice {
                id: "allow".into(),
                label: "允许一次".into(),
            },
            GateChoice {
                id: "deny".into(),
                label: "拒绝".into(),
            },
        ];
    }
    if let Some(rec) = &g.recommended {
        if let Some(pos) = choices.iter().position(|c| &c.id == rec || &c.label == rec) {
            let rc = choices.remove(pos);
            choices.insert(0, rc);
        }
    }

    let mut btns: Vec<AnyElement> = Vec::new();
    for (i, ch) in choices.iter().enumerate() {
        let choice_id = ch.id.clone();
        let label = if ch.label.is_empty() {
            ch.id.clone()
        } else {
            ch.label.clone()
        };
        let low = format!("{}{}", ch.id, label).to_lowercase();
        let kind = if low.contains('拒')
            || low.contains("deny")
            || low.contains("reject")
            || low.contains("no")
        {
            k::BtnKind::Danger
        } else if i == 0 {
            k::BtnKind::Ok
        } else {
            k::BtnKind::Primary
        };
        let st_b = st.clone();
        let g_id = g.id.clone();
        let digest = g.action_digest.clone();
        let rev = g.revision;
        let gid_for_tid = g.id.clone();
        let chid_for_tid = choice_id.clone();
        btns.push(
            k::btn(
                label,
                kind,
                &format!("gate-{gid_for_tid}-{chid_for_tid}"),
                move || {
                    if st_b.busy_gate.get() == g_id {
                        return;
                    }
                    st_b.resolve_gate(&g_id, &choice_id, &digest, rev);
                },
            )
            .into_element(),
        );
    }

    let st_badge = st.clone();
    let gid_badge = g.id.clone();
    let summary = g.summary.clone();
    let title = if g.title.is_empty() {
        "门禁审批请求".to_string()
    } else {
        g.title.clone()
    };

    card()
        .w_full()
        .bg(t::ac(0x241E10))
        .border_color(t::warn().opacity(0.45))
        .p(px(14.0))
        .flex_col()
        .gap(px(9.0))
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
                        .gap(px(8.0))
                        .child(k::pill(risk_label.to_string(), risk_tone))
                        .child(
                            text(k::sh(title))
                                .text_size(px(13.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t::text()),
                        ),
                )
                .child(k::mono_label(
                    format!("rev {} · {}", g.revision, short_digest(&g.action_digest)),
                    10.5,
                    t::text_muted(),
                )),
        )
        .when(!summary.is_empty(), |v| {
            v.child(
                text(k::sh(summary))
                    .text_size(px(12.0))
                    .font_family("Menlo, monospace")
                    .text_color(t::text_sec())
                    .select_text(),
            )
        })
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(view().flex_row().items_center().gap(px(8.0)).children(btns))
                .child(when(
                    move || st_badge.busy_gate.get() == gid_badge,
                    || k::text_label("正在提交裁决…", 11.5, t::warn()).into_element(),
                )),
        )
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
                        .gap(px(8.0))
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
                    .text_color(t::text_muted()),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_end()
                .gap(px(8.0))
                .child(view().flex_1().child(k::text_field(
                    st_i.steer_text,
                    "给 Agent 输入补充指令或纠偏（中文组字安全，⌘↵ 发送）…",
                    "input-steer",
                    true,
                    56.0,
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
