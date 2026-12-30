use crate::pty::PtySession;
use crate::state::{Store, pty_spawn};
use crate::theme as t;
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_base::{Terminal, TerminalApi, terminal};
use nsh_core::prelude::*;
use std::sync::Arc;
use std::time::Duration;

pub fn terminal_panel(st: Store, cwd_override: Option<String>, popout: bool) -> View {
    let pty_slot = stored(None::<Arc<PtySession>>);

    let slot_ctrlc = pty_slot;
    let slot_restart = pty_slot;
    let slot_clear = pty_slot;
    let st_restart = st.clone();
    let st_pop = st.clone();
    let st_title_cwd = cwd_override.clone();

    let mut tools: Vec<AnyElement> = vec![
        k::btn_small(
            "中断 Ctrl-C",
            k::BtnKind::Secondary,
            "btn-term-ctrlc",
            move || {
                if let Some(p) = slot_ctrlc.get() {
                    p.write(b"\x03");
                }
            },
        )
        .into_element(),
        k::btn_small("清屏", k::BtnKind::Ghost, "btn-term-clear", move || {
            if let Some(p) = slot_clear.get() {
                p.write(b"clear\r");
            }
        })
        .into_element(),
        k::btn_small(
            "重启 Shell",
            k::BtnKind::Secondary,
            "btn-term-restart",
            move || {
                slot_restart.with(|s| {
                    if let Some(p) = s.take() {
                        p.stop();
                    }
                });
                st_restart.terminal_session.update(|n| *n += 1);
            },
        )
        .into_element(),
    ];
    if !popout {
        tools.push(
            k::btn_small(
                "独立窗口 ↗",
                k::BtnKind::Ghost,
                "btn-term-popout",
                move || {
                    st_pop.term_window_open.set(true);
                },
            )
            .into_element(),
        );
    }

    let st_sess_items = st.clone();
    let st_sess_row = st.clone();
    let cwd_for_row = cwd_override.clone();

    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(8.0))
        .child(
            card()
                .px(px(12.0))
                .py(px(8.0))
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(k::dot(0x3CC98A, 7.0))
                        .child(k::text_label(
                            "交互式终端（真 PTY · 原生 ANSI 渲染）",
                            12.0,
                            t::text(),
                        ))
                        .child(
                            text(move || {
                                if let Some(o) = &st_title_cwd {
                                    k::sh(crate::timeline::truncate_chars(o, 40))
                                } else {
                                    k::sh("当前任务工作目录 / HOME")
                                }
                            })
                            .text_size(px(10.8))
                            .text_color(t::text_muted()),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .children(tools),
                ),
        )
        .child(
            card()
                .flex_1()
                .h_full()
                .overflow_hidden()
                .bg(t::ac(0x0F0E0C))
                .p(px(4.0))
                .child(each(
                    move || {
                        vec![format!(
                            "{}-{}",
                            st_sess_items.selected_id.get(),
                            st_sess_items.terminal_session.get()
                        )]
                    },
                    |s: &String| s.clone(),
                    move |_key: ReadSignal<String>, _| -> AnyElement {
                        build_pty_view(pty_slot, st_sess_row.clone(), cwd_for_row.clone())
                    },
                )),
        )
}

fn build_pty_view(
    slot: Stored<Option<Arc<PtySession>>>,
    st: Store,
    cwd_override: Option<String>,
) -> AnyElement {
    let cwd = cwd_override.unwrap_or_else(|| {
        let eff = st.ledger.get().task.effective_cwd;
        if !eff.is_empty() {
            eff
        } else {
            std::env::var("HOME").unwrap_or_else(|_| "/".to_string())
        }
    });
    let pty_opt = pty_spawn(&cwd);
    if let Some(p) = &pty_opt {
        slot.with(|s| *s = Some(p.clone()));
    } else {
        slot.with(|s| *s = None);
    }
    let pty_owned = stored(pty_opt);
    cleanup(move || {
        pty_owned.with(|o| {
            if let Some(p) = o.take() {
                p.stop();
            }
        });
    });

    let cref = component_ref::<Terminal>();
    let slot_tick = slot;
    let cref_tick = cref;
    set_interval(Duration::from_millis(40), move || {
        if let Some(p) = slot_tick.get() {
            let bytes = p.drain_output(400);
            if !bytes.is_empty() {
                if let Some(api) = cref_tick.api::<TerminalApi>() {
                    api.write_bytes(&bytes);
                }
            }
        }
    });

    terminal()
        .w_full()
        .h_full()
        .font_size(px(12.0))
        .line_height(px(17.0))
        .component_ref(&cref)
        .on_data(move |s: &SharedString| {
            if let Some(p) = slot.get() {
                p.write(s.as_bytes());
            }
        })
        .test_id("embedded-terminal")
        .into_element()
}
