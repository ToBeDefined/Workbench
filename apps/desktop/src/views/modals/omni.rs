use super::composer::recent_repo_picker;
use crate::state::{DesktopIntent, Store};
use crate::theme as t;
use crate::ui_kit as k;
use nsh_core::prelude::*;

pub(super) fn omni_modal(st: Store) -> AnyElement {
    let st_dismiss = st.clone();
    k::modal_card(
        st.omni_open(),
        "modal-omni",
        640.0,
        590.0,
        move || st_dismiss.dispatch(DesktopIntent::CloseOmni),
        move || {
            let st_mode_cond = st.clone();
            let st_search_body = st.clone();
            let st_disp_cond = st.clone();
            let st_disp_body = st.clone();
            view()
                .flex_col()
                .h(px(570.0))
                .child(when(
                    move || !st_mode_cond.omni_dispatch_mode().get(),
                    move || omni_command_palette_body(st_search_body.clone()).into_element(),
                ))
                .child(when(
                    move || st_disp_cond.omni_dispatch_mode().get(),
                    move || omni_quick_dispatch_body(st_disp_body.clone()).into_element(),
                ))
                .into_element()
        },
    )
}

pub(super) fn omni_command_palette_body(st: Store) -> View {
    let key_opts = || nsh_core::element::KeyOptions {
        when: nsh_core::keymap::When::Always,
        ..Default::default()
    };
    let st_up = st.clone();
    on_key_with("up", key_opts(), move |_| {
        st_up.move_omni_selection(-1);
    });
    let st_down = st.clone();
    on_key_with("down", key_opts(), move |_| {
        st_down.move_omni_selection(1);
    });
    let st_enter = st.clone();
    on_key_with("enter", key_opts(), move |_| {
        st_enter.execute_selected_palette_item();
    });

    let st_close = st.clone();
    let st_val = st.clone();
    let st_chg = st.clone();
    let st_quick = st.clone();
    let st_searching = st.clone();
    let st_items = st.clone();
    let st_empty = st.clone();
    let st_row = st.clone();

    let search_bar = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(16.0))
        .py(px(12.0))
        .border_b(px(1.0))
        .border_color(t::border())
        .child(k::themed_svg_icon("search", 15.0))
        .child(
            k::text_field_on_change(
                "命令面板搜索",
                st_val.omni.omni_query,
                "搜索任务、历史对话、视图与操作，或输入目标快速派发…",
                "input-omni-goal",
                false,
                34.0,
                move |v: &str| st_chg.set_omni_query(v.to_string()),
            )
            .flex_1()
            .auto_focus(true),
        )
        .child(k::btn_small(
            "快速派发",
            k::BtnKind::Secondary,
            "btn-omni-switch-dispatch",
            move || {
                let q = st_quick.omni.omni_query.get();
                st_quick.enter_omni_dispatch_mode(&q);
            },
        ));

    let results_list = scroll().flex_1().w_full().child(
        view()
            .flex_col()
            .gap(px(4.0))
            .p(px(12.0))
            .test_id("omni-palette-results")
            .child(each(
                move || {
                    let items = st_items.palette_items();
                    let mut out: Vec<(bool, crate::store_logic::PaletteItem)> =
                        Vec::with_capacity(items.len());
                    let mut last_section = None;
                    for item in items {
                        let show_header = last_section != Some(item.section);
                        last_section = Some(item.section);
                        out.push((show_header, item));
                    }
                    out
                },
                |(_, item): &(bool, crate::store_logic::PaletteItem)| item.id.clone(),
                move |entry: ReadSignal<(bool, crate::store_logic::PaletteItem)>,
                      idx: ReadSignal<usize>|
                      -> AnyElement {
                    let (show_header, item) = entry.get();
                    let section_label = item.section.label_zh();
                    let row_idx = idx.get();
                    let st_bg = st_row.clone();
                    let st_bd = st_row.clone();
                    let st_press = st_row.clone();
                    let action = item.action.clone();
                    let test_id = format!("palette-item-{}", item.id);

                    let mut container = view().w_full().flex_col().gap(px(4.0));
                    if show_header {
                        container = container.child(
                            view()
                                .px(px(8.0))
                                .pt(px(if row_idx == 0 { 2.0 } else { 8.0 }))
                                .pb(px(2.0))
                                .child(
                                    text(section_label)
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t::text_muted()),
                                ),
                        );
                    }

                    let mut right_meta = view().flex_row().items_center().gap(px(6.0)).flex_none();
                    if let Some(badge) = item.badge.clone() {
                        right_meta = right_meta.child(
                            view()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(5.0))
                                .bg(t::chip_bg())
                                .child(
                                    text(badge)
                                        .text_size(px(10.0))
                                        .text_color(t::text_sec())
                                        .number_of_lines(1),
                                ),
                        );
                    }
                    if let Some(sc) = item.shortcut {
                        right_meta = right_meta.child(k::kbd_hint(sc));
                    }

                    let row = k::interactive_row(&test_id, move || {
                        st_press.execute_palette_action(action.clone());
                    })
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .border(px(1.0))
                    .bg(move || {
                        if st_bg.omni_selected_idx().get() == row_idx {
                            t::accent().opacity(0.16)
                        } else {
                            t::card_alt().opacity(0.6)
                        }
                    })
                    .border_color(move || {
                        if st_bd.omni_selected_idx().get() == row_idx {
                            t::accent().opacity(0.55)
                        } else {
                            t::hairline()
                        }
                    })
                    .hover(|s| s.bg(t::accent().opacity(0.12)))
                    .child(
                        view()
                            .flex_1()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                text(item.title.clone())
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t::text())
                                    .number_of_lines(1),
                            )
                            .child(
                                text(item.subtitle.clone())
                                    .text_size(px(11.0))
                                    .text_color(t::text_sec())
                                    .number_of_lines(2),
                            ),
                    )
                    .child(right_meta);

                    container.child(row).into_element()
                },
            ))
            .child(when(
                move || st_empty.palette_items().is_empty(),
                || {
                    view()
                        .py(px(28.0))
                        .items_center()
                        .child(k::text_label(
                            "暂无匹配结果，试试输入任务关键字或点击「快速派发」",
                            12.0,
                            t::text_muted(),
                        ))
                        .into_element()
                },
            )),
    );

    let footer = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(16.0))
        .py(px(10.0))
        .border_t(px(1.0))
        .border_color(t::border())
        .child(k::text_label(
            "↑↓ 选择 · ↵ 执行 · Esc 关闭",
            11.0,
            t::text_muted(),
        ))
        .child(
            text(move || {
                if st_searching.omni_searching().get() {
                    k::sh("正在全文检索历史对话…")
                } else {
                    k::sh("支持 FTS5 对话全文检索")
                }
            })
            .text_size(px(11.0))
            .text_color(t::text_sec()),
        );

    view()
        .flex_1()
        .flex_col()
        .h_full()
        .child(k::modal_header(
            "⌘K 命令面板",
            "快速搜索操作、视图、任务与历史对话，或一键派发新任务",
            move || st_close.dispatch(DesktopIntent::CloseOmni),
            "btn-close-omni",
        ))
        .child(search_bar)
        .child(results_list)
        .child(footer)
}

pub(super) fn omni_quick_dispatch_body(st: Store) -> View {
    let st_c = st.clone();
    let st_back = st.clone();
    let st_cancel = st.clone();
    let st_go = st.clone();
    let st_w_bg = st.clone();
    let st_w_lbl = st.clone();
    let st_w_set = st.clone();
    let st_m = st.clone();
    let st_repos = st.clone();
    view()
        .flex_1()
        .flex_col()
        .h_full()
        .child(k::modal_header(
            "⌘K 快速派发",
            "一句话交给 Super-agent，自动进入自主验收闭环（Esc 返回命令面板）",
            move || st_c.dispatch(DesktopIntent::CloseOmni),
            "btn-close-omni",
        ))
        .child(
            scroll().flex_1().w_full().child(
                view()
                    .flex_col()
                    .gap(px(12.0))
                    .p(px(20.0))
                    .child(crate::views::attachments::composer_attachment_chips(
                        st.clone(),
                        workstation_desktop_core::ComposerTarget::Omni,
                    ))
                    .child(crate::views::attachments::composer_mention_picker(
                        st.clone(),
                        workstation_desktop_core::ComposerTarget::Omni,
                    ))
                    .child(k::labeled_text_field_with(
                        "任务目标",
                        st.omni.omni_goal,
                        "例如：把结算模块超时重试逻辑修好并通过所有测试…",
                        "input-omni-goal",
                        true,
                        74.0,
                        |i| i.auto_focus(true),
                    ))
                    .child(crate::views::attachments::composer_attachment_toolbar(
                        st.clone(),
                        workstation_desktop_core::ComposerTarget::Omni,
                    ))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(k::field_label("模式"))
                            .child(k::select_pills(
                                &[
                                    ("autonomy", "自主闭环"),
                                    ("workflow", "工作流"),
                                    ("session", "会话"),
                                ],
                                st.omni_mode(),
                                move |v| st_m.dispatch(DesktopIntent::SetOmniMode(v)),
                                "omni-mode-",
                            )),
                    )
                    .child(k::labeled_text_field(
                        "工程目录（可选）",
                        st.launch.launch_cwd,
                        "留空继承当前任务或默认目录",
                        "input-omni-cwd",
                        false,
                        34.0,
                    ))
                    .child(recent_repo_picker(st_repos, "omni-repo-"))
                    .child(view().flex_row().child(k::toggle_btn(
                        move || {
                            if st_w_lbl.omni_warroom().get() {
                                "✓ 同时提示 Tern 作战室命令".to_string()
                            } else {
                                "＋ 同时提示 Tern 作战室命令".to_string()
                            }
                        },
                        move || st_w_bg.omni_warroom().get(),
                        "toggle-omni-warroom",
                        move || {
                            st_w_set.dispatch(DesktopIntent::ToggleOmniWarroom);
                        },
                    )))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(k::btn_small(
                                "← 返回命令面板",
                                k::BtnKind::Secondary,
                                "btn-omni-back-palette",
                                move || {
                                    st_back.exit_omni_dispatch_mode();
                                },
                            ))
                            .child(
                                view()
                                    .flex_row()
                                    .gap(px(8.0))
                                    .child(k::btn_small(
                                        "取消",
                                        k::BtnKind::Secondary,
                                        "btn-cancel-omni",
                                        move || {
                                            st_cancel.dispatch(DesktopIntent::CloseOmni);
                                        },
                                    ))
                                    .child(k::btn_loading(
                                        "立即派发 (⌘↵)",
                                        "派发中…",
                                        st.launch_busy(),
                                        k::BtnKind::Primary,
                                        "btn-launch-omni",
                                        move || {
                                            st_go.launch_omni();
                                        },
                                    )),
                            ),
                    ),
            ),
        )
}

pub(super) fn shortcuts_cheatsheet_modal(st: Store) -> AnyElement {
    let st_dismiss = st.clone();
    k::modal_card(
        st.shortcuts_modal_open(),
        "modal-shortcuts",
        560.0,
        520.0,
        move || st_dismiss.close_shortcuts_modal(),
        move || {
            let st_close = st.clone();
            let st_done = st.clone();
            let groups: &[(&str, &[(&str, &str)])] = &[
                (
                    "全局导航与命令",
                    &[
                        (
                            "⌘K",
                            "打开命令面板（搜索任务 / 历史对话 / 视图 / 快速派发）",
                        ),
                        ("⌘N", "新建任务（完整配置）"),
                        ("⌘B", "折叠 / 展开左侧任务栏"),
                        ("⌘⇧F", "聚焦侧栏任务搜索框"),
                        ("⌘,", "打开连接与设置"),
                        ("? / ⌘/", "打开或关闭本快捷键速查表"),
                    ],
                ),
                (
                    "任务工作台子标签（非编辑状态）",
                    &[
                        ("1", "会话与时间线 (Session)"),
                        ("2", "代码变更 Diff (Changes)"),
                        ("3", "验证与移动端 (Verify)"),
                        ("4", "上下文与工作流 (Context)"),
                        ("5", "内置终端 (Terminal)"),
                    ],
                ),
                (
                    "弹窗与输入操作",
                    &[
                        ("↑ / ↓", "在命令面板结果列表中上下移动"),
                        ("↵", "执行命令面板当前选中项"),
                        ("⌘↵", "提交插话 / 发起新建或快速派发任务"),
                        ("Esc", "关闭当前顶层弹窗或返回上一级"),
                    ],
                ),
            ];

            let mut body = view().flex_col().gap(px(14.0)).p(px(20.0));
            for (group_title, rows) in groups {
                let mut sec = view()
                    .flex_col()
                    .gap(px(6.0))
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .bg(t::card_alt())
                    .border(px(1.0))
                    .border_color(t::border())
                    .child(
                        text(*group_title)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t::text()),
                    );
                for (keys, desc) in *rows {
                    sec = sec.child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .py(px(3.0))
                            .child(
                                text(*desc)
                                    .text_size(px(11.8))
                                    .text_color(t::text_sec())
                                    .flex_1(),
                            )
                            .child(k::kbd_hint(keys)),
                    );
                }
                body = body.child(sec);
            }

            view()
                .flex_col()
                .h(px(500.0))
                .child(k::modal_header(
                    "键盘快捷键速查表",
                    "按 Esc 或再次按 ⌘/ 关闭",
                    move || st_close.close_shortcuts_modal(),
                    "btn-close-shortcuts",
                ))
                .child(scroll().flex_1().w_full().child(body))
                .child(
                    view()
                        .flex_row()
                        .justify_end()
                        .px(px(20.0))
                        .py(px(12.0))
                        .border_t(px(1.0))
                        .border_color(t::border())
                        .child(k::btn_small(
                            "完成",
                            k::BtnKind::Primary,
                            "btn-done-shortcuts",
                            move || st_done.close_shortcuts_modal(),
                        )),
                )
                .into_element()
        },
    )
}
