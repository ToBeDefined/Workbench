use crate::state::Store;
use crate::theme as t;
use crate::ui_kit as k;
use nsh_core::prelude::*;

pub fn unified_titlebar(st: Store) -> impl IntoElement {
    let st_sb = st.clone();
    let st_sb_exp = st.clone();
    let st_omni = st.clone();
    let st_new = st.clone();
    let st_conn = st.clone();
    let st_dot_sym = st.clone();
    let st_dot = st.clone();
    let st_mode = st.clone();
    let st_theme = st.clone();

    let inner = view()
        .flex_1()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .pl(px(10.0))
        .pr(px(12.0))
        .gap(px(12.0))
        .child(
            view()
                .flex_1()
                .flex_row()
                .items_center()
                .gap(px(9.0))
                .child(
                    k::icon_button(
                        Some(
                            k::svg_icon(&k::icon_paths("sidebar", "#9C9588"), 15.0).into_element(),
                        ),
                        "侧栏",
                        "切换任务侧栏",
                        k::BtnKind::Ghost,
                        "btn-toggle-sidebar",
                        move || {
                            let open = !st_sb.sidebar_open.get();
                            st_sb.sidebar_open.set(open);
                        },
                    )
                    .expanded(move || Some(st_sb_exp.sidebar_open.get())),
                )
                .child(k::brand_tile(21.0))
                .child(
                    text("Workstation")
                        .text_size(px(13.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t::text()),
                )
                .child(
                    text("›")
                        .text_size(px(12.0))
                        .text_color(t::text_muted())
                        .flex_none(),
                )
                .child(current_crumb(st.clone())),
        )
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .gap(px(9.0))
                .child(pending_gates_pill(st.clone()))
                .child(
                    k::interactive_row("badge-connection", move || st_conn.set_tab("settings"))
                        .flex_row()
                        .items_center()
                        .min_h(px(k::MIN_POINTER_TARGET_PX))
                        .min_w(px(k::MIN_POINTER_TARGET_PX))
                        .gap(px(6.0))
                        .px(px(9.0))
                        .py(px(4.5))
                        .rounded_full()
                        .bg(t::chip_bg())
                        .border(px(1.0))
                        .border_color(t::hairline())
                        .hover(|s| s.bg(t::btn_sec_hover()))
                        .child(
                            text(move || {
                                k::sh(if st_dot_sym.connected.get() {
                                    "●"
                                } else {
                                    "○"
                                })
                            })
                            .text_size(px(10.0))
                            .text_color(move || {
                                if !st_dot.connected.get() {
                                    t::bad()
                                } else if st_dot.conn_mode.get() == "wss" {
                                    t::cyan()
                                } else {
                                    t::ok()
                                }
                            })
                            .flex_none(),
                        )
                        .child(
                            text(move || {
                                let mode = match st_mode.conn_mode.get().as_str() {
                                    "wss" => "远程 WSS",
                                    _ => "本地 UDS",
                                };
                                let status = if st_mode.connected.get() {
                                    "已连接"
                                } else {
                                    "未连接"
                                };
                                k::sh(format!("{mode} · {status}"))
                            })
                            .text_size(px(11.0))
                            .text_color(t::text_sec())
                            .number_of_lines(1),
                        ),
                )
                .child(omni_trigger(st_omni))
                .child(
                    k::interactive_row("btn-theme-picker", move || st_theme.open_theme_modal())
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(9.0))
                        .py(px(5.5))
                        .rounded(px(9.0))
                        .bg(t::chip_bg())
                        .border(px(1.0))
                        .border_color(t::hairline())
                        .transition_all()
                        .duration(150.0)
                        .hover(|s| s.bg(t::btn_sec_hover()))
                        .child(view().size(px(7.0)).rounded_full().bg(t::accent()))
                        .child(view().size(px(7.0)).rounded_full().bg(t::warn()))
                        .child(view().size(px(7.0)).rounded_full().bg(t::ok()))
                        .child(text("主题").text_size(px(11.5)).text_color(t::text_sec())),
                )
                .child(k::btn(
                    "+ 新建任务",
                    k::BtnKind::Primary,
                    "btn-new-task",
                    move || {
                        st_new.open_composer();
                    },
                )),
        );

    nsh_base::title_bar()
        .h(px(46.0))
        .w_full()
        .flex_row()
        .items_center()
        .bg(t::bg_side())
        .border_b(px(1.0))
        .border_color(t::hairline())
        .child(inner)
}

fn pending_gates_pill(st: Store) -> AnyElement {
    let st_cond = st.clone();
    when(
        move || st_cond.overview.get().stats.open_gates > 0,
        move || {
            let st_press = st.clone();
            let st_cnt = st.clone();
            k::interactive_row("badge-pending-gates", move || {
                st_press.jump_to_first_pending_gate();
            })
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .px(px(9.5))
            .py(px(4.5))
            .rounded_full()
            .bg(t::warn().opacity(0.14))
            .border(px(1.0))
            .border_color(t::warn().opacity(0.36))
            .transition_colors()
            .duration(150.0)
            .hover(|s| {
                s.bg(t::warn().opacity(0.22))
                    .border_color(t::warn().opacity(0.55))
            })
            .child(
                text(move || {
                    let n = st_cnt.overview.get().stats.open_gates;
                    k::sh(format!("◆ {n} 待审批"))
                })
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t::warn())
                .number_of_lines(1),
            )
            .into_element()
        },
    )
    .into_element()
}

fn omni_trigger(st: Store) -> nsh_base::ButtonElement {
    let st_press = st.clone();
    k::interactive_row("btn-omni", move || {
        st_press.omni_goal.set(String::new());
        st_press.omni_open.set(true);
    })
    .w(px(196.0))
    .flex_row()
    .items_center()
    .gap(px(7.0))
    .px(px(10.0))
    .py(px(5.5))
    .rounded(px(9.0))
    .bg(t::track_bg())
    .border(px(1.0))
    .border_color(t::border())
    .transition_all()
    .duration(150.0)
    .hover(|s| s.bg(t::btn_sec()).border_color(t::accent().opacity(0.4)))
    .child(k::svg_icon(&k::icon_paths("search", "#8C8579"), 13.0))
    .child(
        text("搜索或派发任务…")
            .text_size(px(11.5))
            .text_color(t::text_muted())
            .flex_1(),
    )
    .child(k::kbd_hint("⌘K"))
}

fn current_crumb(st: Store) -> Text {
    text(move || {
        let tab = st.active_tab.get();
        if tab == "task" {
            let sel = st.selected_id.get();
            if sel.is_empty() {
                return k::sh("任务工作台".to_string());
            }
            let title = st
                .overview
                .get()
                .missions
                .into_iter()
                .find(|m| m.id == sel)
                .map(|m| m.title)
                .unwrap_or_else(|| sel.clone());
            k::sh(crate::timeline::truncate_chars(&title, 34))
        } else {
            let name = match tab.as_str() {
                "board" => "任务看板",
                "pool" => "资源与设备",
                "mr" => "GitLab MR",
                "code" => "代码浏览",
                "settings" => "连接与设置",
                _ => "任务工作台",
            };
            k::sh(name.to_string())
        }
    })
    .text_size(px(12.0))
    .text_color(t::text_muted())
    .number_of_lines(1)
    .flex_shrink(1.0)
}
