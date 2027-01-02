use crate::state::Store;
use crate::theme as t;
use crate::types::TimelineItem;
use crate::ui_kit as k;
use nsh_base::{MarkdownOptions, text_view};
use nsh_core::prelude::*;
use std::sync::Arc;

pub(super) fn timeline_scroll(st: Store) -> View {
    let st_items = st.clone();
    let st_row = st.clone();
    let st_load_cond = st.clone();
    let st_err_cond = st.clone();
    let st_err_body = st.clone();
    let st_hint_cond = st.clone();
    let st_live = st.clone();
    let st_more_cond = st.clone();
    let st_more_btn = st.clone();
    let scroll_ref = element_ref();
    let scroll_ref_eff = scroll_ref;
    let last_state = stored((String::new(), 0_i64, 0_usize));
    let st_eff = st.clone();

    effect(move || {
        let tid = st_eff.selected_id().get();
        let items = st_eff.timeline().get();
        let n = items.len();
        let tail_seq = items.last().map(|it| it.seq).unwrap_or(0);
        let should_scroll = last_state.with(|cur| {
            let changed = workstation_desktop_core::should_auto_scroll_timeline(
                &cur.0, cur.1, cur.2, &tid, tail_seq, n,
            );
            *cur = (tid.clone(), tail_seq, n);
            changed
        });
        if should_scroll && n > 0 && st_eff.highlighted_event_seq().get_untracked() == 0 {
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
                        .child(when(
                            {
                                let st_hl_c = st.clone();
                                move || st_hl_c.highlighted_event_seq().get() > 0
                            },
                            {
                                let st_hl_b = st.clone();
                                move || {
                                    let st_hl_lbl = st_hl_b.clone();
                                    let st_hl_clear = st_hl_b.clone();
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(10.0))
                                        .px(px(12.0))
                                        .py(px(8.0))
                                        .rounded(px(10.0))
                                        .bg(t::accent().opacity(0.12))
                                        .border(px(1.0))
                                        .border_color(t::accent().opacity(0.4))
                                        .test_id("timeline-jump-banner")
                                        .child(
                                            text(move || {
                                                let sq = st_hl_lbl.highlighted_event_seq().get();
                                                k::sh(format!(
                                                    "已定位到搜索匹配事件 #{sq} 附近上下文"
                                                ))
                                            })
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t::accent_soft()),
                                        )
                                        .child(k::btn_small(
                                            "返回最新",
                                            k::BtnKind::Secondary,
                                            "btn-timeline-jump-latest",
                                            move || {
                                                let tid = st_hl_clear.selected_id().get();
                                                if !tid.is_empty() {
                                                    st_hl_clear.select_task(&tid);
                                                }
                                            },
                                        ))
                                        .into_element()
                                }
                            },
                        ))
                        .child(when(
                            move || st_more_cond.timeline_has_more().get(),
                            move || {
                                let st_load = st_more_btn.clone();
                                let st_lbl = st_more_btn.clone();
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
                                    .border_color(t::border())
                                    .test_id("timeline-truncation-banner")
                                    .child(k::text_label(
                                        "当前仅展示最近事件，还有更早的执行历史未加载",
                                        11.5,
                                        t::text_sec(),
                                    ))
                                    .child(
                                        k::interactive_row("btn-load-older-timeline", move || {
                                            st_load.load_older_timeline();
                                        })
                                        .px(px(10.0))
                                        .py(px(4.5))
                                        .rounded(px(7.0))
                                        .bg(t::btn_sec())
                                        .border(px(1.0))
                                        .border_color(t::border())
                                        .hover(|s| s.bg(t::btn_sec_hover()))
                                        .child(
                                            text(move || {
                                                if st_lbl.timeline_loading_older().get() {
                                                    k::sh("正在加载更早事件…")
                                                } else {
                                                    k::sh("加载更早事件")
                                                }
                                            })
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t::text()),
                                        ),
                                    )
                                    .into_element()
                            },
                        ))
                        .child(each(
                            move || st_items.timeline().get().as_ref().clone(),
                            |it: &Arc<TimelineItem>| format!("{}-{}", it.seq, it.ts),
                            move |item: ReadSignal<Arc<TimelineItem>>, _idx: ReadSignal<usize>| -> AnyElement {
                                timeline_row(st_row.clone(), item).into_element()
                            },
                        ))
                        .child(live_stream_bubble(st_live))
                        .child(when(
                            move || {
                                st_load_cond.timeline_state().get().is_loading()
                                    && st_load_cond.timeline().get().is_empty()
                                    && st_load_cond.stream_text().get().is_empty()
                                    && st_load_cond.stream_thought().get().is_empty()
                            },
                            || {
                                k::loading_state("正在加载执行时间线…", "timeline-loading-state")
                                    .into_element()
                            },
                        ))
                        .child(when(
                            move || {
                                st_err_cond.timeline_state().get().is_error()
                                    && st_err_cond.timeline().get().is_empty()
                            },
                            move || {
                                let msg = st_err_body
                                    .timeline_state()
                                    .get()
                                    .error_message()
                                    .unwrap_or("加载失败")
                                    .to_string();
                                let st_retry = st_err_body.clone();
                                k::error_state(
                                    "加载执行时间线失败",
                                    msg,
                                    "重试",
                                    "btn-timeline-retry",
                                    move || st_retry.load_timeline(),
                                )
                                .into_element()
                            },
                        ))
                        .child(when(
                            move || {
                                !st_hint_cond.timeline_state().get().is_loading()
                                    && !st_hint_cond.timeline_state().get().is_error()
                                    && st_hint_cond.timeline().get().is_empty()
                                    && st_hint_cond.stream_text().get().is_empty()
                                    && st_hint_cond.stream_thought().get().is_empty()
                            },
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
    let st_cond = st.clone();
    when(
        move || {
            !st_cond.stream_text().get().is_empty() || !st_cond.stream_thought().get().is_empty()
        },
        move || {
            let st_th_cond = st.clone();
            let st_th_body = st.clone();
            let st_txt_cond = st.clone();
            let st_md = st.clone();
            view()
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .p(px(4.0))
                .child(when(
                    move || !st_th_cond.stream_thought().get().is_empty(),
                    move || {
                        let thought_expanded = k::DisclosureState::new(false);
                        let st_th_txt = st_th_body.clone();
                        k::flat_card()
                            .w_full()
                            .overflow_hidden()
                            .bg(t::sub_card())
                            .border_color(t::hairline())
                            .child(
                                view()
                                    .flex_col()
                                    .child(
                                        k::interactive_row(
                                            "live-thought-drawer-toggle",
                                            move || {
                                                thought_expanded.toggle();
                                            },
                                        )
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .px(px(12.0))
                                        .py(px(7.0))
                                        .expanded(move || Some(thought_expanded.is_open()))
                                        .hover(|s| s.bg(t::hover_tint(0.025)))
                                        .child(
                                            text(move || {
                                                if thought_expanded.is_open() {
                                                    "▾"
                                                } else {
                                                    "▸"
                                                }
                                            })
                                            .text_size(px(11.5))
                                            .text_color(t::text_muted())
                                            .w(px(12.0)),
                                        )
                                        .child(
                                            view()
                                                .size(px(6.5))
                                                .rounded_full()
                                                .bg(t::accent())
                                                .animate_pulse(),
                                        )
                                        .child(k::text_label("思考过程", 11.5, t::text_sec()))
                                        .child(
                                            text(move || {
                                                if thought_expanded.is_open() {
                                                    "点击收起"
                                                } else {
                                                    "点击展开"
                                                }
                                            })
                                            .text_size(px(10.5))
                                            .text_color(t::text_muted()),
                                        ),
                                    )
                                    .child(when(
                                        move || thought_expanded.is_open(),
                                        move || {
                                            let st_inner = st_th_txt.clone();
                                            k::well()
                                                .mx(px(12.0))
                                                .mb(px(10.0))
                                                .p(px(10.0))
                                                .child(
                                                    scroll().max_h(px(220.0)).w_full().child(
                                                        text(move || {
                                                            k::sh(st_inner.stream_thought().get())
                                                        })
                                                        .text_size(px(11.5))
                                                        .font_family("SF Mono, Menlo, monospace")
                                                        .text_color(t::text_sec())
                                                        .select_text(),
                                                    ),
                                                )
                                                .into_element()
                                        },
                                    )),
                            )
                            .into_element()
                    },
                ))
                .child(when(
                    move || !st_txt_cond.stream_text().get().is_empty(),
                    move || {
                        let st_md_inner = st_md.clone();
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(8.0))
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
                                    .child(k::text_label(
                                        "Agent 正在输出…",
                                        11.5,
                                        t::accent_soft(),
                                    )),
                            )
                            .child(
                                text_view()
                                    .w_full()
                                    .markdown({
                                        let stream = st_md_inner.stream_text();
                                        move || k::some_sh(stream.get())
                                    })
                                    .options(streaming_md_opts()),
                            )
                            .into_element()
                    },
                ))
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

fn resolve_checkpoint(st: &Store, it: &TimelineItem) -> Option<crate::types::Checkpoint> {
    st.checkpoint_by_id(&it.checkpoint_id).or_else(|| {
        if it.checkpoint_id.is_empty() {
            None
        } else {
            Some(crate::types::Checkpoint {
                id: it.checkpoint_id.clone(),
                task_id: st.selected_id().get(),
                run_id: String::new(),
                attempt: it.attempt,
                tree_oid: String::new(),
                tree_hash: it.tree_hash.clone(),
                ref_name: String::new(),
                created_at: it.ts,
            })
        }
    })
}

fn timeline_row(st: Store, item: ReadSignal<Arc<TimelineItem>>) -> AnyElement {
    let m = motion().entering(MotionPreset::FadeInUp);
    let init_item = item.get();

    match init_item.kind.as_str() {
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
                    .child(
                        text(move || k::sh(item.get().title.as_str()))
                            .text_size(px(11.0))
                            .text_color(t::accent_soft())
                            .line_height(px(11.0 * 1.38)),
                    )
                    .child(
                        text(move || k::sh(item.get().text.as_str()))
                            .text_size(px(13.0))
                            .line_height(px(20.0))
                            .text_color(t::text())
                            .select_text(),
                    ),
            )
            .into_element(),
        "agent" => {
            let st_copy = st.clone();
            let copy_tid = format!("btn-agent-copy-{}", init_item.seq);
            view()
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
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(k::btn_small(
                                    "复制",
                                    k::BtnKind::Ghost,
                                    &copy_tid,
                                    move || {
                                        let txt = item.get().text.clone();
                                        spawn(async move {
                                            let _ = set_clipboard_text(txt).await;
                                        });
                                        st_copy.set_notice("已复制 Agent 回复到剪贴板", "ok");
                                    },
                                ))
                                .child(
                                    text(move || {
                                        k::sh(crate::timeline::format_time_hms(item.get().ts))
                                    })
                                    .text_size(px(10.5))
                                    .text_color(t::text_muted())
                                    .font_family("SF Mono, Menlo, monospace"),
                                ),
                        ),
                )
                .child(
                    text_view()
                        .w_full()
                        .markdown(move || k::some_sh(item.get().text.as_str()))
                        .options(static_md_opts()),
                )
                .into_element()
        }
        "tool" | "tool_err" => tool_card(st, item, m).into_element(),
        "checkpoint" => {
            let cp_id_for_tid = init_item.checkpoint_id.clone();
            let st_can = st.clone();
            let st_click = st.clone();
            let st_no_git = st.clone();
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
                        .child(k::pill_dynamic(
                            move || k::sh(format!("Turn {}", item.get().attempt)),
                            || "accent",
                        ))
                        .child(
                            text(move || k::sh(item.get().title.as_str()))
                                .text_size(px(12.0))
                                .text_color(t::text()),
                        )
                        .child(
                            text(move || k::sh(item.get().text.as_str()))
                                .text_size(px(10.5))
                                .text_color(t::text_muted())
                                .font_family("SF Mono, Menlo, monospace"),
                        ),
                )
                .child(when(
                    move || {
                        let it = item.get();
                        st_can.ledger().get().is_git_repo
                            && resolve_checkpoint(&st_can, &it).is_some()
                    },
                    move || {
                        let st_fk = st_click.clone();
                        let st_rw = st_click.clone();
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(k::btn_small(
                                "从快照分叉",
                                k::BtnKind::Secondary,
                                &format!("btn-timeline-fork-{cp_id_for_tid}"),
                                move || {
                                    let cur = item.get();
                                    if let Some(cp) = resolve_checkpoint(&st_fk, &cur) {
                                        st_fk.request_fork(cp);
                                    }
                                },
                            ))
                            .child(k::btn_small(
                                "回退到此快照",
                                k::BtnKind::Secondary,
                                &format!("btn-timeline-rewind-{cp_id_for_tid}"),
                                move || {
                                    let cur = item.get();
                                    if let Some(cp) = resolve_checkpoint(&st_rw, &cur) {
                                        st_rw.request_rewind(cp);
                                    }
                                },
                            ))
                            .into_element()
                    },
                ))
                .child(when(
                    move || {
                        let it = item.get();
                        !(st_no_git.ledger().get().is_git_repo
                            && resolve_checkpoint(&st_no_git, &it).is_some())
                    },
                    move || {
                        k::text_label("非 Git 工作区（已禁用）", 10.5, t::text_muted())
                            .into_element()
                    },
                ))
                .into_element()
        }
        "verify" | "done" | "error" | "gate" | "rewind" => {
            let tone_of = |it: &TimelineItem| -> String {
                if it.kind == "gate" {
                    "warn".to_string()
                } else {
                    it.tone.clone()
                }
            };
            view()
                .w_full()
                .flex_row()
                .items_start()
                .gap(px(11.0))
                .p(px(11.0))
                .rounded(px(10.0))
                .bg(move || t::tone_color(&tone_of(&item.get())).opacity(0.06))
                .border(px(1.0))
                .border_color(move || t::tone_color(&tone_of(&item.get())).opacity(0.20))
                .bind_motion(&m)
                .child(
                    view()
                        .w(px(22.0))
                        .h(px(22.0))
                        .rounded_full()
                        .bg(move || t::tone_color(&tone_of(&item.get())).opacity(0.16))
                        .items_center()
                        .justify_center()
                        .flex_none()
                        .child(
                            text(move || {
                                let it = item.get();
                                let tone = tone_of(&it);
                                k::sh(workstation_desktop_core::timeline_event_glyph(
                                    &it.kind, &tone,
                                ))
                            })
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(move || t::tone_color(&tone_of(&item.get()))),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            text(move || k::sh(item.get().title.as_str()))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || t::tone_color(&tone_of(&item.get()))),
                        )
                        .child(when(
                            move || !item.get().text.is_empty(),
                            move || {
                                text(move || k::sh(item.get().text.as_str()))
                                    .text_size(px(12.0))
                                    .line_height(px(18.0))
                                    .text_color(t::text_sec())
                                    .select_text()
                                    .into_element()
                            },
                        )),
                )
                .into_element()
        }
        _ => view().into_element(),
    }
}

fn tool_card(st: Store, item: ReadSignal<Arc<TimelineItem>>, m: Motion) -> View {
    let init = item.get();
    let init_badge = workstation_desktop_core::derive_tool_status_badge(&init.state, &init.kind);
    let expanded = k::DisclosureState::new(init_badge.is_running || init_badge.is_failed);
    let toggle_tid = format!("tool-card-toggle-{}", init.seq);
    let copy_output_tid = format!("btn-tool-copy-output-{}", init.seq);

    k::flat_card()
        .w_full()
        .overflow_hidden()
        .bg(t::sub_card())
        .border_color(move || {
            let it = item.get();
            if workstation_desktop_core::derive_tool_status_badge(&it.state, &it.kind).is_failed {
                t::bad().opacity(0.35)
            } else {
                t::hairline()
            }
        })
        .bind_motion(&m)
        .child(
            view()
                .flex_col()
                .child(
                    k::interactive_row(&toggle_tid, move || {
                        expanded.toggle();
                    })
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(9.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .expanded(move || Some(expanded.is_open()))
                    .hover(|s| s.bg(t::hover_tint(0.025)))
                    .child(
                        text(move || if expanded.is_open() { "▾" } else { "▸" })
                            .text_size(px(11.5))
                            .text_color(t::text_muted())
                            .w(px(12.0)),
                    )
                    .child(tool_state_dot(item))
                    .child(
                        text(move || k::sh(item.get().title.as_str()))
                            .text_size(px(12.0))
                            .font_family("SF Mono, Menlo, monospace")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t::text())
                            .flex_none(),
                    )
                    .child(
                        text(move || {
                            let it = item.get();
                            let summary = it
                                .text
                                .lines()
                                .next()
                                .filter(|s| !s.is_empty())
                                .or_else(|| it.output.lines().next())
                                .unwrap_or("");
                            k::sh(crate::timeline::truncate_chars(summary, 100))
                        })
                        .text_size(px(11.5))
                        .font_family("SF Mono, Menlo, monospace")
                        .text_color(t::text_muted())
                        .number_of_lines(1)
                        .flex_1(),
                    )
                    .child(k::pill_dynamic(
                        move || {
                            let it = item.get();
                            k::sh(
                                workstation_desktop_core::derive_tool_status_badge(
                                    &it.state, &it.kind,
                                )
                                .label,
                            )
                        },
                        move || {
                            let it = item.get();
                            workstation_desktop_core::derive_tool_status_badge(&it.state, &it.kind)
                                .tone
                        },
                    )),
                )
                .child(when(
                    move || expanded.is_open(),
                    move || {
                        let st_copy = st.clone();
                        let copy_tid = copy_output_tid.clone();
                        view()
                            .flex_col()
                            .gap(px(8.0))
                            .mx(px(12.0))
                            .mb(px(10.0))
                            .child(when(
                                move || !item.get().text.is_empty(),
                                move || {
                                    view()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(k::text_label("输入参数", 10.5, t::text_muted()))
                                        .child(
                                            k::well().p(px(10.0)).child(
                                                text(move || k::sh(item.get().text.as_str()))
                                                    .text_size(px(11.5))
                                                    .font_family("SF Mono, Menlo, monospace")
                                                    .text_color(t::text_sec())
                                                    .select_text(),
                                            ),
                                        )
                                        .into_element()
                                },
                            ))
                            .child(when(
                                move || !item.get().output.is_empty(),
                                move || {
                                    let st_btn = st_copy.clone();
                                    let btn_tid = copy_tid.clone();
                                    view()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    text(move || {
                                                        let it = item.get();
                                                        if workstation_desktop_core::derive_tool_status_badge(
                                                            &it.state,
                                                            &it.kind,
                                                        )
                                                        .is_failed
                                                        {
                                                            "错误输出"
                                                        } else {
                                                            "输出结果"
                                                        }
                                                    })
                                                    .text_size(px(10.5))
                                                    .text_color(t::text_muted()),
                                                )
                                                .child(k::btn_small(
                                                    "复制输出",
                                                    k::BtnKind::Ghost,
                                                    &btn_tid,
                                                    move || {
                                                        let out_txt = item.get().output.clone();
                                                        spawn(async move {
                                                            let _ = set_clipboard_text(out_txt).await;
                                                        });
                                                        st_btn.set_notice(
                                                            "已复制工具输出到剪贴板",
                                                            "ok",
                                                        );
                                                    },
                                                )),
                                        )
                                        .child(
                                            k::well().p(px(10.0)).child(
                                                scroll().max_h(px(240.0)).w_full().child(
                                                    text(move || k::sh(item.get().output.as_str()))
                                                        .text_size(px(11.5))
                                                        .font_family("SF Mono, Menlo, monospace")
                                                        .text_color(t::text_sec())
                                                        .select_text(),
                                                ),
                                            ),
                                        )
                                        .into_element()
                                },
                            ))
                            .into_element()
                    },
                )),
        )
}

fn tool_state_dot(item: ReadSignal<Arc<TimelineItem>>) -> View {
    view()
        .size(px(7.0))
        .flex_none()
        .items_center()
        .justify_center()
        .child(when(
            move || {
                let it = item.get();
                let b = workstation_desktop_core::derive_tool_status_badge(&it.state, &it.kind);
                b.is_running && !b.is_failed
            },
            || {
                view()
                    .size(px(7.0))
                    .rounded_full()
                    .bg(t::accent())
                    .animate_pulse()
                    .into_element()
            },
        ))
        .child(when(
            move || {
                let it = item.get();
                let b = workstation_desktop_core::derive_tool_status_badge(&it.state, &it.kind);
                !b.is_running || b.is_failed
            },
            move || {
                view()
                    .size(px(7.0))
                    .rounded_full()
                    .bg(move || {
                        let it = item.get();
                        if workstation_desktop_core::derive_tool_status_badge(&it.state, &it.kind)
                            .is_failed
                        {
                            t::bad()
                        } else {
                            t::ok()
                        }
                    })
                    .into_element()
            },
        ))
}
