use crate::state::{DesktopIntent, Store, TerminalService};
use crate::theme as t;
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_base::{Terminal, TerminalApi, TerminalEvent, terminal};
use nsh_core::prelude::*;

const TERMINAL_FONT_FAMILY: &str =
    "MesloLGS NF, JetBrainsMono Nerd Font, Menlo, SF Mono, monospace";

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
                                    st_title.resolve_terminal_cwd(st_title_cwd.as_deref());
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
                            st_sess_items.selected_id().get(),
                            local_session.get()
                        )]
                    },
                    |s: &String| s.clone(),
                    move |_key: ReadSignal<String>, _| -> AnyElement {
                        build_pty_view(term_svc, st_sess_row.clone(), cwd_for_row.clone())
                    },
                )))
                .child(when(
                    move || !term_status.get().is_running(),
                    move || {
                        view()
                            .w_full()
                            .px(px(12.0))
                            .py(px(8.0))
                            .mt(px(4.0))
                            .rounded(px(8.0))
                            .bg(move || t::tone_bg(term_status.get().tone()))
                            .border(px(1.0))
                            .border_color(move || {
                                t::tone_color(term_status.get().tone()).opacity(0.28)
                            })
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .test_id("term-exit-banner")
                            .child(
                                text(move || k::sh(term_status.get().banner_message()))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || t::tone_color(term_status.get().tone()))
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
        )
}

fn build_pty_view(
    term_svc: TerminalService,
    st: Store,
    cwd_override: Option<String>,
) -> AnyElement {
    let cref = component_ref::<Terminal>();
    let cref_out = cref;
    term_svc.attach_session(&st, cwd_override.as_deref(), move |bytes| {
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
        .font_size(px(12.0))
        .line_height(px(17.0))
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
