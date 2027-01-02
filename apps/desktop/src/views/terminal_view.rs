use crate::pty::{PtyEvent, PtyExitStatus, PtySession, clamp_pty_size};
use crate::state::{LoadState, Store, pty_spawn};
use crate::theme as t;
use crate::types::{Mission, Overview};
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
pub enum TerminalCwdState {
    Ready(String),
    Loading,
    Error(String),
}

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

fn non_empty_trimmed(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn resolve_terminal_cwd_from_parts(
    cwd_override: Option<&str>,
    selected_id: &str,
    ledger: &Mission,
    ledger_state: &LoadState<()>,
    overview: &Overview,
    force_home: bool,
    home_dir: &str,
) -> TerminalCwdState {
    if let Some(o) = cwd_override.and_then(non_empty_trimmed) {
        return TerminalCwdState::Ready(o);
    }

    let sel = selected_id.trim();
    if sel.is_empty() {
        return TerminalCwdState::Ready(home_dir.to_string());
    }

    let ledger_matches = ledger.task.id == sel;
    if ledger_matches {
        if let Some(eff) = non_empty_trimmed(&ledger.task.effective_cwd) {
            return TerminalCwdState::Ready(eff);
        }
        if let Some(cwd) = non_empty_trimmed(&ledger.task.cwd) {
            return TerminalCwdState::Ready(cwd);
        }
    }

    if let Some(summary) = overview
        .missions
        .iter()
        .find(|m| m.id == sel || m.task_id == sel)
    {
        if let Some(eff) = non_empty_trimmed(&summary.effective_cwd) {
            return TerminalCwdState::Ready(eff);
        }
        if let Some(cwd) = non_empty_trimmed(&summary.cwd) {
            return TerminalCwdState::Ready(cwd);
        }
    }

    if force_home || ledger_matches {
        return TerminalCwdState::Ready(home_dir.to_string());
    }

    match ledger_state {
        LoadState::Error(err) => TerminalCwdState::Error(err.clone()),
        LoadState::Loading | LoadState::Idle => TerminalCwdState::Loading,
        LoadState::Ready(_) | LoadState::Empty => TerminalCwdState::Ready(home_dir.to_string()),
    }
}

pub fn resolve_terminal_cwd_state(
    st: &Store,
    cwd_override: Option<&str>,
    force_home: bool,
) -> TerminalCwdState {
    let selected_id = st.nav.selected_id.get();
    let ledger = st.mission.ledger.get();
    let ledger_state = st.mission.ledger_state.get();
    let overview = st.nav.overview.get();
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_string());
    resolve_terminal_cwd_from_parts(
        cwd_override,
        &selected_id,
        &ledger,
        &ledger_state,
        &overview,
        force_home,
        &home,
    )
}

pub fn resolve_terminal_cwd(st: &Store, cwd_override: Option<&str>) -> String {
    match resolve_terminal_cwd_state(st, cwd_override, false) {
        TerminalCwdState::Ready(cwd) => cwd,
        TerminalCwdState::Loading | TerminalCwdState::Error(_) => {
            std::env::var("HOME").unwrap_or_else(|_| "/".to_string())
        }
    }
}

pub fn terminal_panel(st: Store, cwd_override: Option<String>, popout: bool) -> View {
    let pty_slot = stored(None::<Arc<PtySession>>);
    let local_session = signal(0_u64);
    let viewport_size = signal(DEFAULT_PTY_SIZE);
    let term_status = signal(TerminalStatus::Running);
    let force_home_task = signal(String::new());

    let slot_ctrlc = pty_slot;
    let slot_restart = pty_slot;
    let slot_banner_restart = pty_slot;
    let slot_clear = pty_slot;
    let st_pop = st.clone();
    let st_title = st.clone();
    let st_title_cwd = cwd_override.clone();
    let st_badge_tone = st.clone();
    let st_badge_tone_cwd = cwd_override.clone();
    let st_badge_lbl = st.clone();
    let st_badge_lbl_cwd = cwd_override.clone();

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
                    st_pop.open_term_window();
                },
            )
            .into_element(),
        );
    }

    let st_sess_items = st.clone();
    let cwd_for_items = cwd_override.clone();
    let st_load_cond = st.clone();
    let cwd_for_load = cwd_override.clone();
    let st_err_cond = st.clone();
    let cwd_for_err_cond = cwd_override.clone();
    let st_err_body = st.clone();
    let cwd_for_err_body = cwd_override.clone();
    let st_banner_cond = st.clone();
    let cwd_for_banner = cwd_override.clone();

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
                                move || {
                                    let sel = st_badge_tone.nav.selected_id.get();
                                    let fh = !sel.is_empty() && force_home_task.get() == sel;
                                    match resolve_terminal_cwd_state(
                                        &st_badge_tone,
                                        st_badge_tone_cwd.as_deref(),
                                        fh,
                                    ) {
                                        TerminalCwdState::Loading => "accent",
                                        TerminalCwdState::Error(_) => "bad",
                                        TerminalCwdState::Ready(_) => term_status.get().tone(),
                                    }
                                },
                                move || {
                                    let sel = st_badge_lbl.nav.selected_id.get();
                                    let fh = !sel.is_empty() && force_home_task.get() == sel;
                                    match resolve_terminal_cwd_state(
                                        &st_badge_lbl,
                                        st_badge_lbl_cwd.as_deref(),
                                        fh,
                                    ) {
                                        TerminalCwdState::Loading => "加载目录中".to_string(),
                                        TerminalCwdState::Error(_) => "目录加载失败".to_string(),
                                        TerminalCwdState::Ready(_) => {
                                            term_status.get().badge_label()
                                        }
                                    }
                                },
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
                                let sel = st_title.nav.selected_id.get();
                                let fh = !sel.is_empty() && force_home_task.get() == sel;
                                let label = match resolve_terminal_cwd_state(
                                    &st_title,
                                    st_title_cwd.as_deref(),
                                    fh,
                                ) {
                                    TerminalCwdState::Ready(resolved) => {
                                        crate::timeline::truncate_chars(&resolved, 56)
                                    }
                                    TerminalCwdState::Loading => "正在加载任务目录…".to_string(),
                                    TerminalCwdState::Error(_) => "任务目录加载失败".to_string(),
                                };
                                k::sh(label)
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
                .child(when(
                    move || {
                        let sel = st_load_cond.nav.selected_id.get();
                        let fh = !sel.is_empty() && force_home_task.get() == sel;
                        matches!(
                            resolve_terminal_cwd_state(&st_load_cond, cwd_for_load.as_deref(), fh),
                            TerminalCwdState::Loading
                        )
                    },
                    || k::loading_state("正在加载任务工作目录…", "term-cwd-loading").into_element(),
                ))
                .child(when(
                    move || {
                        let sel = st_err_cond.nav.selected_id.get();
                        let fh = !sel.is_empty() && force_home_task.get() == sel;
                        matches!(
                            resolve_terminal_cwd_state(
                                &st_err_cond,
                                cwd_for_err_cond.as_deref(),
                                fh,
                            ),
                            TerminalCwdState::Error(_)
                        )
                    },
                    move || {
                        let sel = st_err_body.nav.selected_id.get();
                        let fh = !sel.is_empty() && force_home_task.get() == sel;
                        let msg = match resolve_terminal_cwd_state(
                            &st_err_body,
                            cwd_for_err_body.as_deref(),
                            fh,
                        ) {
                            TerminalCwdState::Error(e) => e,
                            _ => "无法获取任务工作目录".to_string(),
                        };
                        let st_retry = st_err_body.clone();
                        let st_home = st_err_body.clone();
                        view()
                            .flex_1()
                            .min_h(px(160.0))
                            .items_center()
                            .justify_center()
                            .p(px(20.0))
                            .test_id("term-cwd-error")
                            .child(
                                view()
                                    .max_w(px(480.0))
                                    .p(px(16.0))
                                    .rounded(px(12.0))
                                    .bg(t::bad().opacity(0.08))
                                    .border(px(1.0))
                                    .border_color(t::bad().opacity(0.32))
                                    .flex_col()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(k::text_label("无法加载任务工作目录", 13.0, t::bad()))
                                    .child(k::text_label(msg, 11.5, t::text_sec()).text_center())
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(k::btn_small(
                                                "重试加载",
                                                k::BtnKind::Secondary,
                                                "btn-term-cwd-retry",
                                                move || st_retry.refresh_ledger(),
                                            ))
                                            .child(k::btn_small(
                                                "在 HOME 中启动",
                                                k::BtnKind::Ghost,
                                                "btn-term-cwd-home",
                                                move || {
                                                    let tid = st_home.nav.selected_id.get();
                                                    force_home_task.set(tid);
                                                },
                                            )),
                                    ),
                            )
                            .into_element()
                    },
                ))
                .child(view().flex_1().h_full().overflow_hidden().child(each(
                    move || {
                        let sel = st_sess_items.nav.selected_id.get();
                        let fh = !sel.is_empty() && force_home_task.get() == sel;
                        match resolve_terminal_cwd_state(
                            &st_sess_items,
                            cwd_for_items.as_deref(),
                            fh,
                        ) {
                            TerminalCwdState::Ready(cwd) => {
                                vec![(format!("{}-{}-{}", sel, local_session.get(), cwd), cwd)]
                            }
                            TerminalCwdState::Loading | TerminalCwdState::Error(_) => Vec::new(),
                        }
                    },
                    |(key, _): &(String, String)| key.clone(),
                    move |item: ReadSignal<(String, String)>, _| -> AnyElement {
                        let (_, cwd) = item.get_untracked();
                        build_pty_view(pty_slot, cwd, viewport_size, term_status)
                    },
                )))
                .child(
                    k::live_region_for_tone(move || k::is_assertive_tone(term_status.get().tone()))
                        .w_full()
                        .test_id("term-exit-live")
                        .child(when(
                            move || {
                                let sel = st_banner_cond.nav.selected_id.get();
                                let fh = !sel.is_empty() && force_home_task.get() == sel;
                                matches!(
                                    resolve_terminal_cwd_state(
                                        &st_banner_cond,
                                        cwd_for_banner.as_deref(),
                                        fh,
                                    ),
                                    TerminalCwdState::Ready(_)
                                ) && !term_status.get().is_running()
                            },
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
                                            .text_color(move || t::tone_color(tone_fg.get().tone()))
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
    cwd: String,
    viewport_size: Signal<(u16, u16)>,
    term_status: Signal<TerminalStatus>,
) -> AnyElement {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{TaskRecord, TaskSummary};

    fn mission_with(id: &str, cwd: &str, effective_cwd: &str) -> Mission {
        Mission {
            task: TaskRecord {
                id: id.to_string(),
                cwd: cwd.to_string(),
                effective_cwd: effective_cwd.to_string(),
                ..TaskRecord::default()
            },
            ..Mission::default()
        }
    }

    fn overview_with(id: &str, cwd: &str, effective_cwd: &str) -> Overview {
        Overview {
            missions: vec![TaskSummary {
                id: id.to_string(),
                cwd: cwd.to_string(),
                effective_cwd: effective_cwd.to_string(),
                ..TaskSummary::default()
            }],
            ..Overview::default()
        }
    }

    #[test]
    fn cwd_resolution_follows_strict_precedence() {
        let ledger = mission_with("t1", "/ledger/cwd", "/ledger/eff");
        let ov = overview_with("t1", "/ov/cwd", "/ov/eff");

        // 1. Explicit override wins over everything
        assert_eq!(
            resolve_terminal_cwd_from_parts(
                Some(" /override "),
                "t1",
                &ledger,
                &LoadState::Ready(()),
                &ov,
                false,
                "/home/user",
            ),
            TerminalCwdState::Ready("/override".to_string())
        );

        // 2. Matching ledger effective_cwd beats ledger cwd and overview
        assert_eq!(
            resolve_terminal_cwd_from_parts(
                None,
                "t1",
                &ledger,
                &LoadState::Ready(()),
                &ov,
                false,
                "/home/user",
            ),
            TerminalCwdState::Ready("/ledger/eff".to_string())
        );

        // 3. Matching ledger cwd beats overview when effective_cwd is empty
        let ledger_cwd_only = mission_with("t1", "/ledger/cwd", "");
        assert_eq!(
            resolve_terminal_cwd_from_parts(
                None,
                "t1",
                &ledger_cwd_only,
                &LoadState::Ready(()),
                &ov,
                false,
                "/home/user",
            ),
            TerminalCwdState::Ready("/ledger/cwd".to_string())
        );

        // 4. Cached overview effective_cwd is used immediately while ledger is still loading
        let empty_ledger = Mission::default();
        assert_eq!(
            resolve_terminal_cwd_from_parts(
                None,
                "t1",
                &empty_ledger,
                &LoadState::Loading,
                &ov,
                false,
                "/home/user",
            ),
            TerminalCwdState::Ready("/ov/eff".to_string())
        );

        // 5. Cached overview cwd is used when overview effective_cwd is empty
        let ov_cwd_only = overview_with("t1", "/ov/cwd", "");
        assert_eq!(
            resolve_terminal_cwd_from_parts(
                None,
                "t1",
                &empty_ledger,
                &LoadState::Loading,
                &ov_cwd_only,
                false,
                "/home/user",
            ),
            TerminalCwdState::Ready("/ov/cwd".to_string())
        );
    }

    #[test]
    fn cwd_resolution_gates_on_loading_and_error_and_falls_back_to_home() {
        let empty_ledger = Mission::default();
        let empty_ov = Overview::default();

        // Pending load for task absent from overview cache -> Loading (never HOME)
        assert_eq!(
            resolve_terminal_cwd_from_parts(
                None,
                "t_new",
                &empty_ledger,
                &LoadState::Loading,
                &empty_ov,
                false,
                "/home/user",
            ),
            TerminalCwdState::Loading
        );

        // Failed ledger load for task absent from overview cache -> Error
        assert_eq!(
            resolve_terminal_cwd_from_parts(
                None,
                "t_new",
                &empty_ledger,
                &LoadState::Error("RPC timeout".to_string()),
                &empty_ov,
                false,
                "/home/user",
            ),
            TerminalCwdState::Error("RPC timeout".to_string())
        );

        // Recovery via force_home starts in HOME
        assert_eq!(
            resolve_terminal_cwd_from_parts(
                None,
                "t_new",
                &empty_ledger,
                &LoadState::Error("RPC timeout".to_string()),
                &empty_ov,
                true,
                "/home/user",
            ),
            TerminalCwdState::Ready("/home/user".to_string())
        );

        // Loaded task with empty directories falls back to HOME
        let loaded_empty = mission_with("t_empty", "", "");
        assert_eq!(
            resolve_terminal_cwd_from_parts(
                None,
                "t_empty",
                &loaded_empty,
                &LoadState::Ready(()),
                &empty_ov,
                false,
                "/home/user",
            ),
            TerminalCwdState::Ready("/home/user".to_string())
        );

        // No task selected falls back to HOME
        assert_eq!(
            resolve_terminal_cwd_from_parts(
                None,
                "",
                &empty_ledger,
                &LoadState::Loading,
                &empty_ov,
                false,
                "/home/user",
            ),
            TerminalCwdState::Ready("/home/user".to_string())
        );
    }
}
