use crate::pty::{PtyEvent, PtyExitStatus, PtySession, clamp_pty_size};
use crate::state::{Store, pty_spawn};
use crate::theme as t;
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_base::{Terminal, TerminalApi, TerminalEvent, terminal};
use nsh_core::prelude::*;
use std::sync::Arc;

const TERMINAL_FONT_FAMILY: &str =
    "MesloLGS NF, JetBrainsMono Nerd Font, Menlo, SF Mono, monospace";
const DEFAULT_PTY_SIZE: (u16, u16) = (100, 30);
const MAX_OUTPUT_BURST_CHUNKS: usize = 400;
const MAX_PENDING_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
enum TerminalStatus {
    Running,
    Exited(Option<PtyExitStatus>),
    SpawnFailed(String),
}

impl TerminalStatus {
    fn is_running(&self) -> bool {
        matches!(self, Self::Running)
    }

    fn tone(&self) -> &'static str {
        match self {
            Self::Running => "ok",
            Self::Exited(Some(status)) if status.is_clean_exit() => "warn",
            Self::Exited(_) | Self::SpawnFailed(_) => "bad",
        }
    }

    fn badge_label(&self) -> String {
        match self {
            Self::Running => "运行中".to_string(),
            Self::Exited(Some(PtyExitStatus::Exited(code))) => format!("已退出 ({code})"),
            Self::Exited(Some(PtyExitStatus::Signaled(sig))) => format!("已终止 (sig {sig})"),
            Self::Exited(_) => "已退出".to_string(),
            Self::SpawnFailed(_) => "启动失败".to_string(),
        }
    }

    fn banner_message(&self) -> String {
        match self {
            Self::Running => String::new(),
            Self::Exited(Some(status)) => status.summary(),
            Self::Exited(None) => "Shell 会话已退出".to_string(),
            Self::SpawnFailed(err) => format!("启动 Shell 失败：{err}"),
        }
    }
}

pub fn resolve_terminal_cwd(st: &Store, cwd_override: Option<&str>) -> String {
    if let Some(o) = cwd_override
        && !o.trim().is_empty()
    {
        return o.trim().to_string();
    }
    let eff = st.ledger.get().task.effective_cwd.clone();
    if !eff.trim().is_empty() {
        return eff;
    }
    std::env::var("HOME").unwrap_or_else(|_| "/".to_string())
}

pub fn terminal_panel(st: Store, cwd_override: Option<String>, popout: bool) -> View {
    let pty_slot = stored(None::<Arc<PtySession>>);
    let local_session = signal(0_u64);
    let viewport_size = signal(DEFAULT_PTY_SIZE);
    let term_status = signal(TerminalStatus::Running);

    let slot_ctrlc = pty_slot;
    let slot_restart = pty_slot;
    let slot_banner_restart = pty_slot;
    let slot_clear = pty_slot;
    let st_pop = st.clone();
    let st_title = st.clone();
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
                term_status.set(TerminalStatus::Running);
                local_session.update(|n| *n += 1);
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
                .gap(px(10.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink(1.0)
                        .child(
                            k::status_badge_dynamic(
                                move || term_status.get().tone(),
                                move || term_status.get().badge_label(),
                            )
                            .test_id("term-status-badge"),
                        )
                        .child(k::text_label(
                            "交互式终端（真 PTY · 原生 ANSI 渲染）",
                            12.0,
                            t::text(),
                        ))
                        .child(
                            text(move || {
                                let resolved =
                                    resolve_terminal_cwd(&st_title, st_title_cwd.as_deref());
                                k::sh(crate::timeline::truncate_chars(&resolved, 56))
                            })
                            .text_size(px(10.8))
                            .font_family("SF Mono, Menlo, monospace")
                            .text_color(t::text_muted())
                            .number_of_lines(1)
                            .test_id("term-header-cwd"),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .flex_none()
                        .children(tools),
                ),
        )
        .child(
            card()
                .flex_1()
                .h_full()
                .flex_col()
                .overflow_hidden()
                .bg(t::well())
                .p(px(4.0))
                .child(view().flex_1().h_full().overflow_hidden().child(each(
                    move || {
                        vec![format!(
                            "{}-{}",
                            st_sess_items.selected_id.get(),
                            local_session.get()
                        )]
                    },
                    |s: &String| s.clone(),
                    move |_key: ReadSignal<String>, _| -> AnyElement {
                        build_pty_view(
                            pty_slot,
                            st_sess_row.clone(),
                            cwd_for_row.clone(),
                            viewport_size,
                            term_status,
                        )
                    },
                )))
                .child(
                    k::live_region_for_tone(move || k::is_assertive_tone(term_status.get().tone()))
                        .w_full()
                        .test_id("term-exit-live")
                        .child(when(
                            move || !term_status.get().is_running(),
                            move || {
                                let tone_bg = term_status;
                                let tone_bd = term_status;
                                let tone_fg = term_status;
                                let msg_sig = term_status;
                                view()
                                    .w_full()
                                    .px(px(12.0))
                                    .py(px(8.0))
                                    .mt(px(4.0))
                                    .rounded(px(8.0))
                                    .bg(move || t::tone_bg(tone_bg.get().tone()))
                                    .border(px(1.0))
                                    .border_color(move || {
                                        t::tone_color(tone_bd.get().tone()).opacity(0.28)
                                    })
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .test_id("term-exit-banner")
                                    .child(
                                        text(move || k::sh(msg_sig.get().banner_message()))
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || {
                                                t::tone_color(tone_fg.get().tone())
                                            })
                                            .flex_1()
                                            .number_of_lines(2),
                                    )
                                    .child(k::btn_small(
                                        "重启 Shell",
                                        k::BtnKind::Primary,
                                        "btn-term-banner-restart",
                                        move || {
                                            slot_banner_restart.with(|s| {
                                                if let Some(p) = s.take() {
                                                    p.stop();
                                                }
                                            });
                                            term_status.set(TerminalStatus::Running);
                                            local_session.update(|n| *n += 1);
                                        },
                                    ))
                                    .into_element()
                            },
                        )),
                ),
        )
}

fn build_pty_view(
    slot: Stored<Option<Arc<PtySession>>>,
    st: Store,
    cwd_override: Option<String>,
    viewport_size: Signal<(u16, u16)>,
    term_status: Signal<TerminalStatus>,
) -> AnyElement {
    let cwd = resolve_terminal_cwd(&st, cwd_override.as_deref());
    let (init_cols, init_rows) = viewport_size.get_untracked();
    let pty_opt = match pty_spawn(&cwd, init_cols, init_rows) {
        Ok(p) => {
            slot.with(|s| *s = Some(p.clone()));
            term_status.set(TerminalStatus::Running);
            Some(p)
        }
        Err(err) => {
            slot.with(|s| *s = None);
            term_status.set(TerminalStatus::SpawnFailed(err.to_string()));
            None
        }
    };
    let event_rx = pty_opt.as_ref().and_then(|p| p.take_event_rx());
    let pty_owned = stored(pty_opt);
    let pty_tick = pty_owned;
    let pty_resize = pty_owned;
    let pty_input = pty_owned;
    cleanup(move || {
        pty_owned.with(|o| {
            if let Some(p) = o.take() {
                p.stop();
            }
        });
    });

    let cref = component_ref::<Terminal>();
    let cref_tick = cref;
    if let Some(mut rx) = event_rx {
        spawn(async move {
            let mut pending = Vec::new();
            while let Some(event) = rx.recv().await {
                let mut exited: Option<PtyExitStatus> = None;
                let mut chunks = 0usize;
                match event {
                    PtyEvent::Output(chunk) => {
                        pending.extend_from_slice(&chunk);
                        chunks = 1;
                    }
                    PtyEvent::Exited(status) => exited = Some(status),
                }
                if exited.is_none() {
                    while chunks < MAX_OUTPUT_BURST_CHUNKS {
                        match rx.try_recv() {
                            Ok(PtyEvent::Output(chunk)) => {
                                pending.extend_from_slice(&chunk);
                                chunks += 1;
                            }
                            Ok(PtyEvent::Exited(status)) => {
                                exited = Some(status);
                                break;
                            }
                            Err(_) => break,
                        }
                    }
                }
                if !pending.is_empty() {
                    if let Some(api) = cref_tick.api::<TerminalApi>() {
                        api.write_bytes(&pending);
                        pending.clear();
                    } else if pending.len() > MAX_PENDING_BYTES {
                        let excess = pending.len() - MAX_PENDING_BYTES;
                        pending.drain(..excess);
                    }
                }
                if let Some(status) = exited {
                    if term_status.get_untracked().is_running() {
                        term_status.set(TerminalStatus::Exited(Some(status)));
                    }
                    break;
                }
            }
            if let Some(p) = pty_tick.get()
                && !p.is_running()
                && term_status.get_untracked().is_running()
            {
                term_status.set(TerminalStatus::Exited(p.exit_status()));
            }
        });
    }

    terminal()
        .w_full()
        .h_full()
        .font_family(TERMINAL_FONT_FAMILY)
        .font_size(px(12.0))
        .line_height(px(17.0))
        .component_ref(&cref)
        .on_resize(move |e: &TerminalEvent| {
            if let TerminalEvent::Resize(cols, rows) = e {
                let c = (*cols).min(u16::MAX as u32) as u16;
                let r = (*rows).min(u16::MAX as u32) as u16;
                let clamped = clamp_pty_size(c, r);
                if viewport_size.get_untracked() != clamped {
                    viewport_size.set(clamped);
                }
                if let Some(p) = pty_resize.get() {
                    p.resize(clamped.0, clamped.1);
                }
            }
        })
        .on_data(move |s: &SharedString| {
            if let Some(p) = pty_input.get() {
                p.write(s.as_bytes());
            }
        })
        .test_id("embedded-terminal")
        .into_element()
}
