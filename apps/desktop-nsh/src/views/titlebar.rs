use crate::state::Store;
use crate::theme as t;
use crate::ui_kit as k;
use nsh_core::prelude::*;

pub fn unified_titlebar(st: Store) -> impl IntoElement {
    let st_sb = st.clone();
    let st_omni = st.clone();
    let st_new = st.clone();
    let st_conn = st.clone();
    let st_dot = st.clone();
    let st_mode = st.clone();

    let inner = view()
        .flex_1()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(10.0))
        .gap(px(10.0))
        .child(
            view()
                .flex_1()
                .flex_row()
                .items_center()
                .gap(px(9.0))
                .child(
                    view()
                        .px(px(7.0))
                        .py(px(5.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(t::ac(0xFFFFFF).opacity(0.07)))
                        .on_press(move || {
                            let open = !st_sb.sidebar_open.get();
                            st_sb.sidebar_open.set(open);
                        })
                        .test_id("btn-toggle-sidebar")
                        .child(k::svg_icon(&k::icon_paths("sidebar", "#A8B4CA"), 15.0)),
                )
                .child(k::svg_icon(&k::icon_paths("brand", "#818CF8"), 17.0))
                .child(
                    text("Workbench")
                        .text_size(px(13.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t::text()),
                )
                .child(
                    text("· Super-agent")
                        .text_size(px(11.5))
                        .text_color(t::text_muted()),
                )
                .child(current_crumb(st.clone()))
                .child(current_status_pill(st.clone())),
        )
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded_full()
                        .bg(t::ac(0x182235))
                        .cursor_pointer()
                        .hover(|s| s.bg(t::ac(0x232F48)))
                        .on_press(move || st_conn.set_tab("settings"))
                        .child(
                            view()
                                .size(px(7.0))
                                .rounded_full()
                                .bg(move || {
                                    if !st_dot.connected.get() {
                                        t::bad()
                                    } else if st_dot.conn_mode.get() == "wss" {
                                        t::cyan()
                                    } else {
                                        t::ok()
                                    }
                                }),
                        )
                        .child(
                            text(move || {
                                k::sh(match st_mode.conn_mode.get().as_str() {
                                    "wss" => "远程 WSS".to_string(),
                                    _ => "本地 UDS".to_string(),
                                })
                            })
                            .text_size(px(11.0))
                            .text_color(t::text_sec()),
                        )
                        .test_id("badge-connection"),
                )
                .child(k::btn("⌘K 快速派发", k::BtnKind::Secondary, "btn-omni", move || {
                    st_omni.omni_goal.set(String::new());
                    st_omni.omni_open.set(true);
                }))
                .child(k::btn("+ 新建任务", k::BtnKind::Primary, "btn-topbar-new-task", move || {
                    st_new.open_composer();
                })),
        );

    nsh_base::title_bar()
        .h(px(46.0))
        .w_full()
        .flex_row()
        .items_center()
        .bg(t::bg_side())
        .border_b(px(1.0))
        .border_color(t::border())
        .child(inner)
}

fn current_crumb(st: Store) -> Text {
    text(move || {
        let tab = st.active_tab.get();
        if tab == "task" {
            let sel = st.selected_id.get();
            if sel.is_empty() {
                return k::sh("/ 任务工作台");
            }
            let title = st
                .overview
                .get()
                .missions
                .into_iter()
                .find(|m| m.id == sel)
                .map(|m| m.title)
                .unwrap_or_else(|| sel.clone());
            k::sh(format!("/ {}", crate::timeline::truncate_chars(&title, 28)))
        } else {
            let name = match tab.as_str() {
                "board" => "任务看板",
                "pool" => "资源与设备",
                "mr" => "GitLab MR",
                "code" => "代码浏览",
                "settings" => "连接与设置",
                _ => "任务工作台",
            };
            k::sh(format!("/ {name}"))
        }
    })
    .text_size(px(12.2))
    .text_color(t::text_sec())
    .number_of_lines(1)
    .flex_shrink(1.0)
}

fn current_status_pill(st: Store) -> AnyElement {
    let st_cond = st.clone();
    when(
        move || st_cond.active_tab.get() == "task" && !st_cond.selected_id.get().is_empty(),
        move || {
            let st2 = st.clone();
            k::status_pill_dynamic(move || {
                let sel = st2.selected_id.get();
                st2.overview
                    .get()
                    .missions
                    .into_iter()
                    .find(|m| m.id == sel)
                    .map(|m| m.status)
                    .unwrap_or_else(|| st2.ledger.get().task.status)
            })
            .into_element()
        },
    )
    .into_element()
}
