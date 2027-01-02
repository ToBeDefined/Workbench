use crate::state::{DesktopIntent, Store, TerminalService};
pub use crate::state::{TerminalCwdState, resolve_terminal_cwd_from_parts};
use crate::ui_kit as k;
use crate::ui_kit::card;
use crate::ui_kit::{Metric, Paint};
use nsh_base::{Terminal, TerminalApi, TerminalEvent, terminal};
use nsh_core::prelude::*;

const TERMINAL_FONT_FAMILY: &str =
    "MesloLGS NF, JetBrainsMono Nerd Font, Menlo, SF Mono, monospace";

pub fn resolve_terminal_cwd_state(
    st: &Store,
    cwd_override: Option<&str>,
    force_home: bool,
) -> TerminalCwdState {
    st.resolve_terminal_cwd_state(cwd_override, force_home)
}

pub fn resolve_terminal_cwd(st: &Store, cwd_override: Option<&str>) -> String {
    st.resolve_terminal_cwd(cwd_override)
}

pub fn terminal_panel(st: Store, cwd_override: Option<String>, popout: bool) -> View {
    let term_svc = TerminalService::new();
    let term_status = term_svc.status();
    let local_session = term_svc.local_session();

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
                term_svc.send_interrupt();
            },
        )
        .into_element(),
        k::btn_small("清屏", k::BtnKind::Ghost, "btn-term-clear", move || {
            term_svc.send_clear();
        })
        .into_element(),
        k::btn_small(
            "重启 Shell",
            k::BtnKind::Secondary,
            "btn-term-restart",
            move || {
                term_svc.restart();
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
                    st_pop.dispatch(DesktopIntent::SetTermWindowOpen(true));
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
        .gap(k::Space::Md.to_points())
        .child(
            card()
                .px(k::Space::Lg.to_points())
                .py(k::Space::Md.to_points())
                .flex_row()
                .items_center()
                .justify_between()
                .gap(Metric::InsetField.points())
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(k::Space::Md.to_points())
                        .flex_shrink(1.0)
                        .child(
                            k::status_badge_dynamic(
                                move || match term_svc
                                    .resolve_cwd_state(&st_badge_tone, st_badge_tone_cwd.as_deref())
                                {
                                    TerminalCwdState::Loading => "accent",
                                    TerminalCwdState::Error(_) => "bad",
                                    TerminalCwdState::Ready(_) => term_status.get().tone(),
                                },
                                move || match term_svc
                                    .resolve_cwd_state(&st_badge_lbl, st_badge_lbl_cwd.as_deref())
                                {
                                    TerminalCwdState::Loading => "加载目录中".to_string(),
                                    TerminalCwdState::Error(_) => "目录加载失败".to_string(),
                                    TerminalCwdState::Ready(_) => term_status.get().badge_label(),
                                },
                            )
                            .test_id("term-status-badge"),
                        )
                        .child(k::text_label(
                            "交互式终端（真 PTY · 原生 ANSI 渲染）",
                            12.0,
                            Paint::Body.color(),
                        ))
                        .child(
                            text(move || {
                                let label = match term_svc
                                    .resolve_cwd_state(&st_title, st_title_cwd.as_deref())
                                {
                                    TerminalCwdState::Ready(resolved) => {
                                        crate::timeline::truncate_chars(&resolved, 56)
                                    }
                                    TerminalCwdState::Loading => "正在加载任务目录…".to_string(),
                                    TerminalCwdState::Error(_) => "任务目录加载失败".to_string(),
                                };
                                k::sh(label)
                            })
                            .text_size(Metric::TypeTimestamp.points())
                            .font_family("SF Mono, Menlo, monospace")
                            .text_color(Paint::Hint.color())
                            .number_of_lines(1)
                            .test_id("term-header-cwd"),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(k::Space::Sm.to_points())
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
                .bg(Paint::Recessed.color())
                .p(k::Space::Xs.to_points())
                .child(when(
                    move || {
                        matches!(
                            term_svc.resolve_cwd_state(&st_load_cond, cwd_for_load.as_deref()),
                            TerminalCwdState::Loading
                        )
                    },
                    || k::loading_state("正在加载任务工作目录…", "term-cwd-loading").into_element(),
                ))
                .child(when(
                    move || {
                        matches!(
                            term_svc.resolve_cwd_state(&st_err_cond, cwd_for_err_cond.as_deref()),
                            TerminalCwdState::Error(_)
                        )
                    },
                    move || {
                        let msg = match term_svc
                            .resolve_cwd_state(&st_err_body, cwd_for_err_body.as_deref())
                        {
                            TerminalCwdState::Error(e) => e,
                            _ => "无法获取任务工作目录".to_string(),
                        };
                        let st_retry = st_err_body.clone();
                        let st_home = st_err_body.clone();
                        view()
                            .flex_1()
                            .min_h(Metric::HeightTerminalMin.points())
                            .items_center()
                            .justify_center()
                            .p(k::Space::Xxl.to_points())
                            .test_id("term-cwd-error")
                            .child(
                                view()
                                    .max_w(Metric::WidthTerminalHint.points())
                                    .p(k::Space::Xl.to_points())
                                    .rounded(Metric::CornerCard.points())
                                    .bg(Paint::Error.color().opacity(0.08))
                                    .border(Metric::StrokeOutline.points())
                                    .border_color(Paint::Error.color().opacity(0.32))
                                    .flex_col()
                                    .items_center()
                                    .gap(k::Space::Md.to_points())
                                    .child(k::text_label(
                                        "无法加载任务工作目录",
                                        13.0,
                                        Paint::Error.color(),
                                    ))
                                    .child(
                                        k::text_label(msg, 11.5, Paint::Secondary.color())
                                            .text_center(),
                                    )
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(k::Space::Md.to_points())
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
                                                    let tid = st_home.selected_id().get();
                                                    term_svc.force_home_for(&tid);
                                                },
                                            )),
                                    ),
                            )
                            .into_element()
                    },
                ))
                .child(view().flex_1().h_full().overflow_hidden().child(each(
                    move || {
                        let sel = st_sess_items.selected_id().get();
                        match term_svc.resolve_cwd_state(&st_sess_items, cwd_for_items.as_deref()) {
                            TerminalCwdState::Ready(cwd) => {
                                vec![(format!("{}-{}-{}", sel, local_session.get(), cwd), cwd)]
                            }
                            TerminalCwdState::Loading | TerminalCwdState::Error(_) => Vec::new(),
                        }
                    },
                    |(key, _): &(String, String)| key.clone(),
                    move |item: ReadSignal<(String, String)>, _| -> AnyElement {
                        let (_, cwd) = item.get_untracked();
                        build_pty_view(term_svc, cwd)
                    },
                )))
                .child(
                    k::live_region_for_tone(move || k::is_assertive_tone(term_status.get().tone()))
                        .w_full()
                        .test_id("term-exit-live")
                        .child(when(
                            move || {
                                matches!(
                                    term_svc.resolve_cwd_state(
                                        &st_banner_cond,
                                        cwd_for_banner.as_deref()
                                    ),
                                    TerminalCwdState::Ready(_)
                                ) && !term_status.get().is_running()
                            },
                            move || {
                                view()
                                    .w_full()
                                    .px(k::Space::Lg.to_points())
                                    .py(k::Space::Md.to_points())
                                    .mt(k::Space::Xs.to_points())
                                    .rounded(Metric::CornerControl.points())
                                    .bg(move || {
                                        Paint::StatusSurface(term_status.get().tone()).color()
                                    })
                                    .border(Metric::StrokeOutline.points())
                                    .border_color(move || {
                                        Paint::Status(term_status.get().tone())
                                            .color()
                                            .opacity(0.28)
                                    })
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(Metric::InsetField.points())
                                    .test_id("term-exit-banner")
                                    .child(
                                        text(move || k::sh(term_status.get().banner_message()))
                                            .text_size(Metric::TypeSmall.points())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || {
                                                Paint::Status(term_status.get().tone()).color()
                                            })
                                            .flex_1()
                                            .number_of_lines(2),
                                    )
                                    .child(k::btn_small(
                                        "重启 Shell",
                                        k::BtnKind::Primary,
                                        "btn-term-banner-restart",
                                        move || {
                                            term_svc.restart();
                                        },
                                    ))
                                    .into_element()
                            },
                        )),
                ),
        )
}

fn build_pty_view(term_svc: TerminalService, cwd: String) -> AnyElement {
    let cref = component_ref::<Terminal>();
    let cref_out = cref;
    term_svc.attach_session_in_cwd(&cwd, move |bytes| {
        if let Some(api) = cref_out.api::<TerminalApi>() {
            api.write_bytes(bytes);
            true
        } else {
            false
        }
    });

    terminal()
        .w_full()
        .h_full()
        .font_family(TERMINAL_FONT_FAMILY)
        .font_size(Metric::TypeLabel.points())
        .line_height(Metric::LineBody.points())
        .component_ref(&cref)
        .on_resize(move |e: &TerminalEvent| {
            if let TerminalEvent::Resize(cols, rows) = e {
                term_svc.resize(*cols, *rows);
            }
        })
        .on_data(move |s: &SharedString| {
            term_svc.send_input(s.as_bytes());
        })
        .test_id("embedded-terminal")
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::LoadState;
    use crate::types::{Mission, Overview, TaskRecord, TaskSummary};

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
