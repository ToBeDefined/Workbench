use crate::state::{DesktopIntent, Store};
use crate::ui_kit as k;
use crate::ui_kit::{Metric, Paint};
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
        .pl(Metric::InsetField.points())
        .pr(k::Space::Lg.to_points())
        .gap(k::Space::Lg.to_points())
        .child(
            view()
                .flex_1()
                .flex_row()
                .items_center()
                .gap(Metric::InsetRelaxed.points())
                .child(
                    k::icon_button(
                        Some(k::themed_svg_icon("sidebar", 15.0).into_element()),
                        "侧栏",
                        "切换任务侧栏",
                        k::BtnKind::Ghost,
                        "btn-toggle-sidebar",
                        move || {
                            st_sb.dispatch(DesktopIntent::ToggleSidebar);
                        },
                    )
                    .expanded(move || Some(st_sb_exp.sidebar_open().get())),
                )
                .child(k::brand_tile(21.0))
                .child(
                    text("Workstation")
                        .text_size(Metric::TypeBody.points())
                        .font_weight(FontWeight::BOLD)
                        .text_color(Paint::Body.color()),
                )
                .child(
                    text("›")
                        .text_size(Metric::TypeLabel.points())
                        .text_color(Paint::Hint.color())
                        .flex_none(),
                )
                .child(current_crumb(st.clone())),
        )
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .gap(Metric::InsetRelaxed.points())
                .child(pending_gates_pill(st.clone()))
                .child(
                    k::interactive_row("badge-connection", move || st_conn.set_tab("settings"))
                        .flex_row()
                        .items_center()
                        .min_h(px(k::MIN_POINTER_TARGET_PX))
                        .min_w(px(k::MIN_POINTER_TARGET_PX))
                        .gap(k::Space::Sm.to_points())
                        .px(Metric::InsetRelaxed.points())
                        .py(Metric::InsetChip.points())
                        .rounded_full()
                        .bg(Paint::Chip.color())
                        .border(Metric::StrokeOutline.points())
                        .border_color(Paint::Divider.color())
                        .hover(|s| s.bg(Paint::ButtonHover.color()))
                        .child(
                            text(move || {
                                k::sh(if st_dot_sym.connected().get() {
                                    "●"
                                } else {
                                    "○"
                                })
                            })
                            .text_size(Metric::TypeMicro.points())
                            .text_color(move || {
                                if !st_dot.connected().get() {
                                    Paint::Error.color()
                                } else if st_dot.conn_mode().get() == "wss" {
                                    Paint::Status("cyan").color()
                                } else {
                                    Paint::Success.color()
                                }
                            })
                            .flex_none(),
                        )
                        .child(
                            text(move || {
                                let mode = match st_mode.conn_mode().get().as_str() {
                                    "wss" => "远程 WSS",
                                    _ => "本地 UDS",
                                };
                                let status = if st_mode.connected().get() {
                                    "已连接"
                                } else {
                                    "未连接"
                                };
                                k::sh(format!("{mode} · {status}"))
                            })
                            .text_size(Metric::TypeCaption.points())
                            .text_color(Paint::Secondary.color())
                            .number_of_lines(1),
                        ),
                )
                .child(omni_trigger(st_omni))
                .child(
                    k::interactive_row("btn-theme-picker", move || st_theme.open_theme_modal())
                        .flex_row()
                        .items_center()
                        .gap(k::Space::Sm.to_points())
                        .px(Metric::InsetRelaxed.points())
                        .py(Metric::InsetDensePlus.points())
                        .rounded(Metric::CornerInput.points())
                        .bg(Paint::Chip.color())
                        .border(Metric::StrokeOutline.points())
                        .border_color(Paint::Divider.color())
                        .transition_all()
                        .duration(150.0)
                        .hover(|s| s.bg(Paint::ButtonHover.color()))
                        .child(
                            view()
                                .size(Metric::InsetRowPlus.points())
                                .rounded_full()
                                .bg(Paint::Action.color()),
                        )
                        .child(
                            view()
                                .size(Metric::InsetRowPlus.points())
                                .rounded_full()
                                .bg(Paint::Warning.color()),
                        )
                        .child(
                            view()
                                .size(Metric::InsetRowPlus.points())
                                .rounded_full()
                                .bg(Paint::Success.color()),
                        )
                        .child(
                            text("主题")
                                .text_size(Metric::TypeSmall.points())
                                .text_color(Paint::Secondary.color()),
                        ),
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
        .h(Metric::HeightPrimaryToolbar.points())
        .w_full()
        .flex_row()
        .items_center()
        .bg(Paint::Sidebar.color())
        .border_b(Metric::StrokeOutline.points())
        .border_color(Paint::Divider.color())
        .child(inner)
}

fn pending_gates_pill(st: Store) -> AnyElement {
    let st_cond = st.clone();
    when(
        move || st_cond.overview().get().stats.open_gates > 0,
        move || {
            let st_press = st.clone();
            let st_cnt = st.clone();
            k::interactive_row("badge-pending-gates", move || {
                st_press.jump_to_first_pending_gate();
            })
            .flex_row()
            .items_center()
            .gap(Metric::InsetDense.points())
            .px(Metric::InsetLabel.points())
            .py(Metric::InsetChip.points())
            .rounded_full()
            .bg(Paint::Warning.color().opacity(0.14))
            .border(Metric::StrokeOutline.points())
            .border_color(Paint::Warning.color().opacity(0.36))
            .transition_colors()
            .duration(150.0)
            .hover(|s| {
                s.bg(Paint::Warning.color().opacity(0.22))
                    .border_color(Paint::Warning.color().opacity(0.55))
            })
            .child(
                text(move || {
                    let n = st_cnt.overview().get().stats.open_gates;
                    k::sh(format!("◆ {n} 待审批"))
                })
                .text_size(Metric::TypeCaption.points())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(Paint::Warning.color())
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
        st_press.dispatch(DesktopIntent::OpenOmni);
    })
    .w(Metric::WidthTitlebarControl.points())
    .flex_row()
    .items_center()
    .gap(Metric::InsetRowPlus.points())
    .px(Metric::InsetField.points())
    .py(Metric::InsetDensePlus.points())
    .rounded(Metric::CornerInput.points())
    .bg(Paint::Track.color())
    .border(Metric::StrokeOutline.points())
    .border_color(Paint::Outline.color())
    .transition_all()
    .duration(150.0)
    .hover(|s| {
        s.bg(Paint::Button.color())
            .border_color(Paint::Action.color().opacity(0.4))
    })
    .child(k::themed_svg_icon("search", 13.0))
    .child(
        text("搜索或派发任务…")
            .text_size(Metric::TypeSmall.points())
            .text_color(Paint::Hint.color())
            .flex_1(),
    )
    .child(k::kbd_hint("⌘K"))
}

fn current_crumb(st: Store) -> Text {
    text(move || {
        let tab = st.effective_tab();
        if tab == "task" {
            let sel = st.selected_id().get();
            let title = st
                .overview()
                .get()
                .missions
                .iter()
                .find(|m| m.id == sel)
                .map(|m| m.title.clone())
                .unwrap_or_else(|| sel.clone());
            k::sh(crate::timeline::truncate_chars(&title, 34))
        } else {
            let name = match tab.as_str() {
                "board" => "任务看板",
                "pool" => "资源与设备",
                "mr" => "GitLab MR",
                "code" => "代码浏览",
                "settings" => "连接与设置",
                "workflow_studio" => "工作流编排",
                _ => "任务工作台",
            };
            k::sh(name.to_string())
        }
    })
    .text_size(Metric::TypeLabel.points())
    .text_color(Paint::Hint.color())
    .number_of_lines(1)
    .flex_shrink(1.0)
}
