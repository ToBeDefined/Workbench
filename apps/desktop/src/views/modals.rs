use crate::state::{DesktopIntent, DraftMrResult, DraftStepStatus, Store};
use crate::theme as t;
use crate::ui_kit as k;
use nsh_core::prelude::*;

pub fn all_modals(st: Store) -> Vec<AnyElement> {
    let mut out = vec![
        super::theme_picker::theme_modal(st.clone()),
        shortcuts_cheatsheet_modal(st.clone()),
        new_task_composer(st.clone()),
        omni_modal(st.clone()),
        draft_mr_modal(st.clone()),
        super::settings::step_up_modal(st.clone()),
        super::pool_mobile::shot_zoom_modal(st.clone()),
        wf_node_modal(st.clone()),
        wf_remove_modal(st.clone()),
        rewind_confirm_modal(st.clone()),
        fork_confirm_modal(st.clone()),
        cancel_confirm_modal(st.clone()),
    ];
    out.extend(super::studio_modals::studio_modals_for_window(
        st.clone(),
        "main",
    ));
    out
}

fn new_task_composer(st: Store) -> AnyElement {
    let st_dismiss = st.clone();
    k::modal_card(
        st.composer_open(),
        "modal-new-task",
        720.0,
        620.0,
        move || st_dismiss.close_composer(),
        move || {
            let st_c1 = st.clone();
            let st_cancel = st.clone();
            let st_submit = st.clone();
            let st_busy = st.clone();
            let st_m = st.clone();
            let st_i = st.clone();
            let st_mode = st.clone();
            let st_model_opts = st.clone();
            let st_model_set = st.clone();
            let st_reason_set = st.clone();
            let st_adv_lbl = st.clone();
            let st_adv_bg = st.clone();
            let st_adv_set = st.clone();
            let st_adv_cond = st.clone();
            let st_adv_body = st.clone();

            let fields = view()
                .flex_col()
                .gap(px(11.0))
                .p(px(20.0))
                .child(super::attachments::composer_attachment_chips(
                    st.clone(),
                    workstation_desktop_core::ComposerTarget::NewTask,
                ))
                .child(super::attachments::composer_mention_picker(
                    st.clone(),
                    workstation_desktop_core::ComposerTarget::NewTask,
                ))
                .child(k::labeled_text_field_with(
                    "任务目标 Goal *",
                    st_m.launch.launch_goal,
                    crate::ui_copy::TASK_GOAL_PLACEHOLDER,
                    "input-goal",
                    true,
                    90.0,
                    |i| i.auto_focus(true),
                ))
                .child(super::attachments::composer_attachment_toolbar(
                    st.clone(),
                    workstation_desktop_core::ComposerTarget::NewTask,
                ))
                .child(k::labeled_text_field(
                    "工程目录 CWD（留空默认当前目录）",
                    st_i.launch.launch_cwd,
                    "/Users/you/Git/project",
                    "input-cwd",
                    false,
                    34.0,
                ))
                .child(recent_repo_picker(st.clone(), "composer-repo-"))
                .child(option_row(
                    "运行模式",
                    k::select_pills(
                        &[
                            ("autonomy", "自主闭环"),
                            ("workflow", "工作流 DAG"),
                            ("session", "会话"),
                        ],
                        st.launch_mode(),
                        move |v| st_mode.dispatch(DesktopIntent::SetLaunchMode(v)),
                        "launch-mode-",
                    ),
                ))
                .child(option_row("先规划再执行", {
                    let st_pm_lbl = st.clone();
                    let st_pm_bg = st.clone();
                    let st_pm_set = st.clone();
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(k::toggle_btn(
                            move || {
                                if st_pm_lbl.launch_plan_mode().get() {
                                    "✓ Plan First（只读规划，审批后修改）".to_string()
                                } else {
                                    "Plan First（关闭 · 直接执行）".to_string()
                                }
                            },
                            move || st_pm_bg.launch_plan_mode().get(),
                            "btn-launch-plan-mode",
                            move || st_pm_set.dispatch(DesktopIntent::ToggleLaunchPlanMode),
                        ))
                        .child(k::text_label(
                            "开启后先只读分析并生成计划，经批准后再允许写入文件",
                            11.0,
                            t::text_muted(),
                        ))
                }))
                .child(when(
                    {
                        let sig = st.launch_mode();
                        move || sig.get() == "workflow"
                    },
                    {
                        let cb = st.clone();
                        move || {
                            super::studio_modals::composer_workflow_tpl_picker(cb.clone())
                                .into_element()
                        }
                    },
                ))
                .child(option_row(
                    "模型预设",
                    k::select_pills_dynamic(
                        move || {
                            let acp = st_model_opts.launch.launch_acp_cmd.get();
                            let drv = if !acp.trim().is_empty() {
                                acp
                            } else {
                                st_model_opts.launch_driver().get()
                            };
                            workstation_desktop_core::model_presets_for_driver(&drv)
                        },
                        st.launch.launch_model.read_only(),
                        move |v| st_model_set.set_launch_model(v),
                        "launch-model-",
                    ),
                ))
                .child(k::labeled_text_field(
                    "自定义模型 ID（留空沿用驱动默认）",
                    st.launch.launch_model,
                    "例如 anthropic/claude-opus-4-1 或 gpt-5.3-codex",
                    "input-launch-model",
                    false,
                    34.0,
                ))
                .child(option_row(
                    "推理强度",
                    k::select_pills(
                        &[
                            ("", "默认"),
                            ("low", "Low"),
                            ("medium", "Medium"),
                            ("high", "High"),
                        ],
                        st.launch_reasoning_effort(),
                        move |v| st_reason_set.set_launch_reasoning_effort(v),
                        "launch-reasoning-",
                    ),
                ))
                .child(view().flex_row().pt(px(2.0)).child(k::disclosure_btn(
                    move || {
                        if st_adv_lbl.composer_advanced_open().get() {
                            "▾ 收起高级选项（验收命令、保护路径、隔离、自主级别、驱动、移动端）"
                                .to_string()
                        } else {
                            "▸ 高级选项（验收命令、隔离、自主级别、驱动、移动端）".to_string()
                        }
                    },
                    move || st_adv_bg.composer_advanced_open().get(),
                    "btn-composer-advanced",
                    move || {
                        st_adv_set.dispatch(DesktopIntent::ToggleComposerAdvanced);
                    },
                )))
                .child(when(
                    move || st_adv_cond.composer_advanced_open().get(),
                    move || {
                        let st_a = st_adv_body.clone();
                        let st_iso = st_adv_body.clone();
                        let st_auto = st_adv_body.clone();
                        let st_drv = st_adv_body.clone();
                        let st_ml = st_adv_body.clone();
                        view()
                            .flex_col()
                            .gap(px(11.0))
                            .p(px(12.0))
                            .rounded(px(10.0))
                            .bg(t::card_alt())
                            .border(px(1.0))
                            .border_color(t::border())
                            .child(k::labeled_text_field(
                                "独立验证命令 Verify Commands（每行或 ; 分隔）",
                                st_adv_body.launch.launch_verify,
                                "./verify.sh\ncargo test --workspace",
                                "input-verify",
                                true,
                                52.0,
                            ))
                            .child(k::labeled_text_field(
                                "保护路径 Protected Paths（防篡改测试脚本）",
                                st_adv_body.launch.launch_protected,
                                "verify.sh, guard.spec",
                                "input-protected",
                                false,
                                34.0,
                            ))
                            .child(option_row(
                                "工作区隔离",
                                k::select_pills(
                                    &[
                                        ("auto", "自动"),
                                        ("in-place", "原地"),
                                        ("worktree", "Worktree"),
                                        ("pool", "并行目录池"),
                                    ],
                                    st_adv_body.launch_iso(),
                                    move |v| st_iso.dispatch(DesktopIntent::SetLaunchIso(v)),
                                    "launch-iso-",
                                ),
                            ))
                            .child(option_row(
                                "自主级别",
                                k::select_pills(
                                    &[("A1", "A1 保守"), ("A2", "A2 标准"), ("A3", "A3 高度自主")],
                                    st_adv_body.launch_auto(),
                                    move |v| st_auto.dispatch(DesktopIntent::SetLaunchAuto(v)),
                                    "launch-auto-",
                                ),
                            ))
                            .child(option_row("Harness 驱动", {
                                let st_drv_opts = st_drv.clone();
                                let st_drv_p = st_drv.clone();
                                super::shell::driver_picker(
                                    st_drv_p,
                                    move || st_drv_opts.driver_options(false),
                                    st_adv_body.launch_driver(),
                                    move |v| st_drv.dispatch(DesktopIntent::SetLaunchDriver(v)),
                                    "launch-driver-",
                                )
                            }))
                            .child(k::labeled_text_field(
                                "自定义 ACP 命令（可选）",
                                st_a.launch.launch_acp_cmd,
                                "例如 codex-acp（填写后走 acp:<cmd>）",
                                "input-acp-cmd",
                                false,
                                34.0,
                            ))
                            .child(when(
                                {
                                    let st_ml_c = st_ml.clone();
                                    move || {
                                        st_ml_c.supports_feature(
                                            workstation_desktop_core::DesktopFeature::MobileLaunch,
                                        )
                                    }
                                },
                                move || mobile_launch_section(st_ml.clone()).into_element(),
                            ))
                            .into_element()
                    },
                ));

            view()
                .flex_col()
                .h(px(580.0))
                .child(k::modal_header(
                    "新建 Super-agent 任务",
                    "发送目标，Agent 自主设计、实现、运行独立验证并自修复直至验收通过",
                    move || st_c1.close_composer(),
                    "btn-close-composer",
                ))
                .child(
                    view()
                        .flex_1()
                        .h_full()
                        .child(scroll().w_full().h_full().child(fields)),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(20.0))
                        .py(px(14.0))
                        .border_t(px(1.0))
                        .border_color(t::border())
                        .child(k::live_status().flex_1().child(when(
                            move || st_busy.launch_busy().get(),
                            || {
                                k::text_label(
                                    "正在派发任务并启动 Super-agent 循环…",
                                    11.5,
                                    t::accent_soft(),
                                )
                                .into_element()
                            },
                        )))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(k::btn(
                                    "取消",
                                    k::BtnKind::Secondary,
                                    "btn-cancel-composer",
                                    move || {
                                        st_cancel.close_composer();
                                    },
                                ))
                                .child(k::btn_loading(
                                    "启动 Super-agent",
                                    "正在启动…",
                                    st.launch_busy(),
                                    k::BtnKind::Primary,
                                    "btn-launch-submit",
                                    move || {
                                        st_submit.launch_from_composer();
                                    },
                                )),
                        ),
                )
                .into_element()
        },
    )
}

fn mobile_launch_section(st: Store) -> View {
    let st_on_bg = st.clone();
    let st_on_lbl = st.clone();
    let st_on_set = st.clone();
    let st_cond = st.clone();
    let st_body = st.clone();
    view()
        .flex_col()
        .gap(px(8.0))
        .child(view().flex_row().child(k::disclosure_btn(
            move || {
                if st_on_lbl.launch_mobile_on().get() {
                    "✓ 已附带移动端构建与 UI 验证".to_string()
                } else {
                    "＋ 附带移动端构建安装与 UI 验证".to_string()
                }
            },
            move || st_on_bg.launch_mobile_on().get(),
            "toggle-launch-mobile",
            move || {
                st_on_set.dispatch(DesktopIntent::ToggleLaunchMobile);
            },
        )))
        .child(when(
            move || st_cond.launch_mobile_on().get(),
            move || {
                let st_p_set = st_body.clone();
                let st_p_sel = st_body.clone();
                let st_a = st_body.clone();
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(k::field_label("目标平台").flex_none())
                            .child(k::select_pills_labeled(
                                "目标平台",
                                &[("ios", "iOS"), ("android", "Android")],
                                st_p_sel.launch_mobile_plat(),
                                move |v| {
                                    st_p_set.dispatch(DesktopIntent::SetLaunchMobilePlatform(v))
                                },
                                "launch-mplat-",
                            )),
                    )
                    .child(
                        k::labeled_text_field_inline(
                            "断言文本",
                            st_a.launch.launch_mobile_assert,
                            "留空仅启动并截图",
                            "input-launch-mobile-assert",
                            32.0,
                        )
                        .flex_1(),
                    )
                    .into_element()
            },
        ))
}

fn option_row(label: &str, control: View) -> View {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(k::field_label(label.to_string()).w(px(86.0)).flex_none())
        .child(
            view()
                .flex_1()
                .flex_row()
                .justify_end()
                .child(control.label(label.to_string())),
        )
}

fn recent_repo_picker(st: Store, id_prefix: &'static str) -> AnyElement {
    let st_cond = st.clone();
    let st_body = st.clone();
    when(
        move || !st_cond.recent_repo_candidates().is_empty(),
        move || {
            let st_list = st_body.clone();
            let st_chip = st_body.clone();
            view()
                .w_full()
                .flex_col()
                .gap(px(5.0))
                .child(k::text_label(
                    "最近工程目录（点击快速选择）",
                    10.8,
                    t::text_muted(),
                ))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(each(
                            move || st_list.recent_repo_candidates(),
                            |p: &String| p.clone(),
                            move |item: ReadSignal<String>, idx: ReadSignal<usize>| -> AnyElement {
                                let path = item.get();
                                let label = std::path::Path::new(&path)
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .map(|name| format!("{name} ({path})"))
                                    .unwrap_or_else(|| path.clone());
                                let tid = format!("{id_prefix}{}", idx.get());
                                let p_sel = path.clone();
                                let p_bg = path.clone();
                                let p_bd = path.clone();
                                let p_tx = path.clone();
                                let p_press = path.clone();
                                let st_sel = st_chip.clone();
                                let st_bg = st_chip.clone();
                                let st_bd = st_chip.clone();
                                let st_tx = st_chip.clone();
                                let st_pr = st_chip.clone();
                                k::interactive_row(&tid, move || st_pr.select_recent_repo(&p_press))
                                    .flex_row()
                                    .items_center()
                                    .min_h(px(k::MIN_POINTER_TARGET_PX))
                                    .px(px(9.0))
                                    .py(px(4.0))
                                    .rounded(px(7.0))
                                    .border(px(1.0))
                                    .selected(move || {
                                        st_sel.launch.launch_cwd.get().trim() == p_sel
                                    })
                                    .bg(move || {
                                        if st_bg.launch.launch_cwd.get().trim() == p_bg {
                                            t::accent().opacity(0.18)
                                        } else {
                                            t::card_alt()
                                        }
                                    })
                                    .border_color(move || {
                                        if st_bd.launch.launch_cwd.get().trim() == p_bd {
                                            t::accent()
                                        } else {
                                            t::border()
                                        }
                                    })
                                    .child(
                                        text(label)
                                            .text_size(px(11.0))
                                            .font_family("SF Mono, Menlo, monospace")
                                            .text_color(move || {
                                                if st_tx.launch.launch_cwd.get().trim() == p_tx {
                                                    t::accent_soft()
                                                } else {
                                                    t::text_sec()
                                                }
                                            })
                                            .number_of_lines(1),
                                    )
                                    .into_element()
                            },
                        )),
                )
                .into_element()
        },
    )
    .into_element()
}

fn omni_modal(st: Store) -> AnyElement {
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

fn omni_command_palette_body(st: Store) -> View {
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

fn omni_quick_dispatch_body(st: Store) -> View {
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
                    .child(super::attachments::composer_attachment_chips(
                        st.clone(),
                        workstation_desktop_core::ComposerTarget::Omni,
                    ))
                    .child(super::attachments::composer_mention_picker(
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
                    .child(super::attachments::composer_attachment_toolbar(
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

fn shortcuts_cheatsheet_modal(st: Store) -> AnyElement {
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

fn draft_mr_modal(st: Store) -> AnyElement {
    let st_dismiss = st.clone();
    k::modal_card(
        st.mr_draft_open(),
        "modal-draft-mr",
        620.0,
        620.0,
        move || st_dismiss.dispatch(DesktopIntent::CloseMrDraft),
        move || {
            let st_c = st.clone();
            let st_cancel = st.clone();
            let st_cancel_dis = st.clone();
            let st_cancel_op = st.clone();
            let st_go = st.clone();
            let st_go_lbl = st.clone();
            let st_go_busy = st.clone();
            let st_res = st.clone();
            let st_res_cond = st.clone();
            let st_col = st.clone();
            let st_step = st.clone();
            let st_step_cond = st.clone();
            let st_step_col = st.clone();
            let st_url_cond = st.clone();
            let st_url_step = st.clone();
            let st_url_txt = st.clone();
            let st_url_open = st.clone();
            let st_url_copy = st.clone();
            let st_prov = st.clone();
            let st_prov_gl = st.clone();
            let st_gl_pid = st.clone();
            let st_info = st.clone();
            let st_ref = st.clone();
            let st_cmt_lbl = st.clone();
            let st_cmt_bg = st.clone();
            let st_cmt_set = st.clone();
            let st_cmt_cond = st.clone();
            let st_cmt_msg = st.clone();
            let st_push_lbl = st.clone();
            let st_push_bg = st.clone();
            let st_push_set = st.clone();
            let st_det_hint = st.clone();

            let fields = view()
                .flex_col()
                .gap(px(11.0))
                .p(px(20.0))
                .child(
                    k::well()
                        .w_full()
                        .px(px(12.0))
                        .py(px(9.0))
                        .child(
                            text(move || {
                                if st_info.mr_draft_branch_loading().get() {
                                    return k::sh("正在检测本地 Git 分支与远端仓库…");
                                }
                                let det = st_info.mr_draft_detached().get();
                                let dirty = st_info.mr_draft_dirty_count().get();
                                let ahead = st_info.mr_draft_ahead().get();
                                let behind = st_info.mr_draft_behind().get();
                                let rem = st_info.mr_draft_remote_url().get();
                                let head_txt = if det {
                                    "Detached HEAD（提交时自动切新分支）"
                                } else {
                                    "已关联分支"
                                };
                                let rem_txt = if rem.is_empty() {
                                    "未检测到 origin"
                                } else {
                                    rem.as_str()
                                };
                                k::sh(format!(
                                    "{head_txt} · 未提交 {dirty} 文件 · ↑{ahead} ↓{behind} · {rem_txt}"
                                ))
                            })
                            .text_size(px(11.0))
                            .font_family("SF Mono, Menlo, monospace")
                            .text_color(t::text_sec())
                            .number_of_lines(2),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .gap(px(10.0))
                        .child(
                            view().flex_1().child(k::labeled_text_field_with(
                                "源分支 Source Branch",
                                st.mr.mr_draft_source,
                                "workstation/my-feature",
                                "input-mr-source",
                                false,
                                34.0,
                                |i| i.auto_focus(true),
                            )),
                        )
                        .child(
                            view().flex_1().child(k::labeled_text_field(
                                "目标分支 Target Branch",
                                st.mr.mr_draft_target,
                                "main",
                                "input-mr-target",
                                false,
                                34.0,
                            )),
                        ),
                )
                .child(when(
                    move || st_det_hint.mr_draft_detached().get(),
                    || {
                        k::text_label(
                            "当前处于 Detached Worktree，提交时将基于上方源分支名自动创建分支（绝不污染 worktree）",
                            11.0,
                            t::warn(),
                        )
                        .into_element()
                    },
                ))
                .child(option_row(
                    "目标平台",
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(k::select_pills(
                            &[("github", "GitHub (gh CLI)"), ("gitlab", "GitLab")],
                            st.mr_draft_provider(),
                            move |v| st_prov.dispatch(DesktopIntent::SetMrDraftProvider(v)),
                            "draft-provider-",
                        ))
                        .child(k::btn_small(
                            "重新检测",
                            k::BtnKind::Ghost,
                            "btn-refresh-branch-info",
                            move || st_ref.refresh_draft_branch_info(None),
                        )),
                ))
                .child(when(
                    move || st_prov_gl.mr_draft_provider().get() == "gitlab",
                    move || {
                        k::labeled_text_field(
                            "GitLab 项目 ID 或路径 (group/repo)",
                            st_gl_pid.mr.mr_project_id,
                            "例如 12345 或 org/project",
                            "input-mr-project-modal",
                            false,
                            34.0,
                        )
                        .into_element()
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(k::toggle_btn(
                            move || {
                                let dirty = st_cmt_lbl.mr_draft_dirty_count().get();
                                if st_cmt_lbl.mr_draft_do_commit().get() {
                                    k::sh(format!("✓ 先提交改动 ({dirty})"))
                                } else {
                                    k::sh(format!("先提交改动 ({dirty})"))
                                }
                            },
                            move || st_cmt_bg.mr_draft_do_commit().get(),
                            "toggle-draft-commit",
                            move || {
                                st_cmt_set.dispatch(DesktopIntent::ToggleMrDraftDoCommit);
                            },
                        ))
                        .child(k::toggle_btn(
                            move || {
                                if st_push_lbl.mr_draft_do_push().get() {
                                    k::sh("✓ 推送到 origin (禁止 force)")
                                } else {
                                    k::sh("推送到 origin (禁止 force)")
                                }
                            },
                            move || st_push_bg.mr_draft_do_push().get(),
                            "toggle-draft-push",
                            move || {
                                st_push_set.dispatch(DesktopIntent::ToggleMrDraftDoPush);
                            },
                        )),
                )
                .child(when(
                    move || {
                        st_cmt_cond.mr_draft_do_commit().get()
                            && (st_cmt_cond.mr_draft_dirty_count().get() > 0
                                || st_cmt_cond.mr_draft_detached().get())
                    },
                    move || {
                        k::labeled_text_field(
                            "提交信息 Commit Message",
                            st_cmt_msg.mr.mr_draft_commit_msg,
                            "feat: describe your changes",
                            "input-mr-commit-msg",
                            false,
                            34.0,
                        )
                        .into_element()
                    },
                ))
                .child(k::labeled_text_field(
                    "Draft PR / MR 标题",
                    st.mr.mr_draft_title,
                    "Draft: 优化结算重试逻辑",
                    "input-mr-title",
                    false,
                    34.0,
                ))
                .child(k::labeled_text_field(
                    "描述",
                    st.mr.mr_draft_desc,
                    "变更说明、验证证据与影响面…",
                    "input-mr-desc",
                    true,
                    82.0,
                ))
                .child(when(
                    move || {
                        st_step_cond.mr_draft_url().get().trim().is_empty()
                            && !matches!(
                                st_step_cond.mr_draft_step_status().get(),
                                DraftStepStatus::Idle
                            )
                    },
                    move || {
                        let st_s = st_step.clone();
                        let st_sc = st_step_col.clone();
                        text(move || k::sh(st_s.mr_draft_step_status().get().message()))
                            .text_size(px(11.2))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || match st_sc.mr_draft_step_status().get() {
                                DraftStepStatus::Failed(_) => t::bad(),
                                DraftStepStatus::Succeeded(_) => t::ok(),
                                DraftStepStatus::Idle | DraftStepStatus::InProgress(_) => {
                                    t::accent_soft()
                                }
                            })
                            .into_element()
                    },
                ))
                .child(when(
                    move || {
                        st_res_cond.mr_draft_url().get().trim().is_empty()
                            && !matches!(st_res_cond.mr_draft_result().get(), DraftMrResult::Idle)
                    },
                    move || {
                        let st_r = st_res.clone();
                        let st_c2 = st_col.clone();
                        text(move || k::sh(st_r.mr_draft_result().get().message()))
                            .text_size(px(11.5))
                            .text_color(move || match st_c2.mr_draft_result().get() {
                                DraftMrResult::Failed(_) => t::bad(),
                                DraftMrResult::Idle | DraftMrResult::Succeeded(_) => t::ok(),
                            })
                            .select_text()
                            .into_element()
                    },
                ));

            let success_banner = when(
                move || !st_url_cond.mr_draft_url().get().trim().is_empty(),
                move || {
                    let st_s = st_url_step.clone();
                    let st_u = st_url_txt.clone();
                    let st_o = st_url_open.clone();
                    let st_cp = st_url_copy.clone();
                    view()
                        .px(px(20.0))
                        .pb(px(10.0))
                        .child(
                            view()
                                .w_full()
                                .px(px(12.0))
                                .py(px(10.0))
                                .rounded(px(10.0))
                                .bg(t::ok().opacity(0.10))
                                .border(px(1.0))
                                .border_color(t::ok().opacity(0.45))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .test_id("draft-pr-success-banner")
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex_col()
                                        .gap(px(3.0))
                                        .child(
                                            text(move || {
                                                let s = st_s.mr_draft_step_status().get();
                                                if s.message().is_empty() {
                                                    k::sh(st_s.mr_draft_result().get().message())
                                                } else {
                                                    k::sh(s.message())
                                                }
                                            })
                                            .text_size(px(11.8))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t::ok())
                                            .number_of_lines(1),
                                        )
                                        .child(
                                            text(move || k::sh(st_u.mr_draft_url().get()))
                                                .text_size(px(11.0))
                                                .font_family("SF Mono, Menlo, monospace")
                                                .text_color(t::text_sec())
                                                .number_of_lines(1)
                                                .select_text(),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_none()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(k::btn_small(
                                            "在浏览器打开",
                                            k::BtnKind::Secondary,
                                            "btn-draft-open-url",
                                            move || {
                                                let u = st_o.mr_draft_url().get();
                                                if !u.trim().is_empty() {
                                                    spawn(async move {
                                                        let _ = open_url(u).await;
                                                    });
                                                }
                                            },
                                        ))
                                        .child(k::btn_small(
                                            "复制链接",
                                            k::BtnKind::Secondary,
                                            "btn-draft-copy-url",
                                            move || {
                                                let u = st_cp.mr_draft_url().get();
                                                if !u.trim().is_empty() {
                                                    spawn(async move {
                                                        let _ = set_clipboard_text(u).await;
                                                    });
                                                    st_cp.set_notice("已复制链接到剪贴板", "ok");
                                                }
                                            },
                                        )),
                                ),
                        )
                        .into_element()
                },
            );

            view()
                .flex_col()
                .h(px(580.0))
                .child(k::modal_header(
                    "交付变更 · 创建 Draft PR / MR",
                    "安全提交、无强推推送分支，并仅创建 Draft PR/MR（绝不自动合并）",
                    move || {
                        st_c.dispatch(DesktopIntent::CloseMrDraft);
                    },
                    "btn-close-draft-mr",
                ))
                .child(
                    view()
                        .flex_1()
                        .h_full()
                        .child(scroll().w_full().h_full().child(fields)),
                )
                .child(success_banner)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .px(px(20.0))
                        .py(px(14.0))
                        .border_t(px(1.0))
                        .border_color(t::border())
                        .child(
                            k::btn_small(
                                "关闭",
                                k::BtnKind::Secondary,
                                "btn-close-draft-mr-2",
                                move || {
                                    st_cancel.dispatch(DesktopIntent::CloseMrDraft);
                                },
                            )
                            .disabled(move || st_cancel_dis.mr_draft_busy().get())
                            .opacity(move || {
                                if st_cancel_op.mr_draft_busy().get() {
                                    0.50_f32
                                } else {
                                    1.0_f32
                                }
                            }),
                        )
                        .child(when(
                            {
                                let st_p = st_go_lbl.clone();
                                move || st_p.mr_draft_provider().get() == "github"
                            },
                            {
                                let st_click = st_go.clone();
                                let st_busy = st_go_busy.clone();
                                move || {
                                    let st_click2 = st_click.clone();
                                    let st_busy2 = st_busy.clone();
                                    k::async_action_button(
                                        "创建 GitHub Draft PR",
                                        Some("创建中…"),
                                        move || st_busy2.mr_draft_busy().get(),
                                        k::BtnKind::Primary,
                                        "btn-create-draft-mr",
                                        move || {
                                            st_click2.create_draft_mr();
                                        },
                                    )
                                    .into_element()
                                }
                            },
                        ))
                        .child(when(
                            move || st_go_lbl.mr_draft_provider().get() != "github",
                            move || {
                                let st_click = st_go.clone();
                                let st_busy = st_go_busy.clone();
                                k::async_action_button(
                                    "创建 Draft MR",
                                    Some("创建中…"),
                                    move || st_busy.mr_draft_busy().get(),
                                    k::BtnKind::Primary,
                                    "btn-create-draft-mr",
                                    move || {
                                        st_click.create_draft_mr();
                                    },
                                )
                                .into_element()
                            },
                        )),
                )
                .into_element()
        },
    )
}

fn wf_node_modal(st: Store) -> AnyElement {
    let st_dismiss = st.clone();
    k::modal_card(
        st.wf_node_modal_open(),
        "modal-wf-node",
        640.0,
        620.0,
        move || st_dismiss.dispatch(DesktopIntent::CloseWfNodeModal),
        move || {
            let st_title_f = st.clone();
            let st_cmd_f = st.clone();
            let st_goal_f = st.clone();
            let st_id_f = st.clone();
            let st_add_id_cond = st.clone();
            let st_edit_id_cond = st.clone();
            let st_edit_id_txt = st.clone();
            let st_kind_sel = st.clone();
            let st_kind_cb = st.clone();
            let st_dep_items = st.clone();
            let st_dep_render = st.clone();
            let st_dep_tail = st.clone();
            let st_dep_root = st.clone();
            let st_rerun_cond = st.clone();
            let st_rerun_bg = st.clone();
            let st_rerun_press = st.clone();
            let st_close_hdr = st.clone();
            let st_busy_ind = st.clone();
            let st_cancel_btn = st.clone();
            let st_save_btn = st.clone();

            let dep_chips = each(
                move || {
                    let exclude = st_dep_items.wf_edit_target_id().get();
                    st_dep_items
                        .wf_active_nodes()
                        .into_iter()
                        .filter(move |n| n.node_id != exclude)
                        .collect::<Vec<_>>()
                },
                |n: &crate::types::NodeViewDto| n.node_id.clone(),
                move |item: nsh_core::prelude::ReadSignal<crate::types::NodeViewDto>,
                      _|
                      -> AnyElement {
                    let st_sel = st_dep_render.clone();
                    let st_press = st_dep_render.clone();
                    let info = item.get();
                    let dep_id = info.node_id;
                    let dep_label = format!("{} ({})", info.title, dep_id);
                    let tid = format!("wf-dep-chip-{}", dep_id);
                    let dep_for_sel = dep_id.clone();
                    k::toggle_chip(
                        dep_label,
                        move || {
                            let cur = st_sel.wf_node_deps().get();
                            cur.split(',').any(|x| x.trim() == dep_for_sel)
                        },
                        &tid,
                        move || st_press.toggle_wf_draft_dep(&dep_id),
                    )
                    .into_element()
                },
            );

            let fields = view()
                .flex_col()
                .gap(px(10.0))
                .p(px(20.0))
                .child(when(
                    move || st_add_id_cond.wf_edit_target_id().get().is_empty(),
                    move || {
                        k::labeled_text_field(
                            "节点 ID（留空由 Core 自动生成）",
                            st_id_f.wf.wf_node_id,
                            "例如 sec_scan 或 mobile_verify",
                            "input-wf-node-id",
                            false,
                            34.0,
                        )
                        .into_element()
                    },
                ))
                .child(when(
                    move || !st_edit_id_cond.wf_edit_target_id().get().is_empty(),
                    move || {
                        let target_id = st_edit_id_txt.wf_edit_target_id();
                        view()
                            .child(
                                text(move || k::sh(format!("正在编辑节点：{}", target_id.get())))
                                    .text_size(px(11.5))
                                    .text_color(t::accent_soft()),
                            )
                            .into_element()
                    },
                ))
                .child(k::labeled_text_field(
                    "节点标题 *",
                    st_title_f.wf.wf_node_title,
                    "例如 安全扫描 / 单元复验 / 移动端回归",
                    "input-wf-node-title",
                    false,
                    34.0,
                ))
                .child(k::field_label("节点类型"))
                .child(k::select_pills(
                    &[("command", "命令验证"), ("agent", "智能体实现")],
                    st_kind_sel.wf_node_kind(),
                    move |v| st_kind_cb.dispatch(DesktopIntent::SetWfNodeKind(v)),
                    "wf-kind-",
                ))
                .child(k::labeled_text_field(
                    "执行命令（command 类型；留空继承父级验收命令）",
                    st_cmd_f.wf.wf_node_command,
                    "例如 cargo test 或 ./verify.sh",
                    "input-wf-node-command",
                    false,
                    34.0,
                ))
                .child(k::labeled_text_field(
                    "节点目标 Goal（agent 类型职责说明）",
                    st_goal_f.wf.wf_node_goal,
                    "说明此节点要完成什么、交付什么证据",
                    "input-wf-node-goal",
                    true,
                    64.0,
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::field_label("依赖前置节点（点击切换）"))
                        .child(
                            view()
                                .flex_row()
                                .gap(px(6.0))
                                .child(k::btn_small(
                                    "接在末端之后",
                                    k::BtnKind::Ghost,
                                    "wf-deps-tail",
                                    move || {
                                        st_dep_tail.wf_draft_deps_preset("tail");
                                    },
                                ))
                                .child(k::btn_small(
                                    "并行起点",
                                    k::BtnKind::Ghost,
                                    "wf-deps-root",
                                    move || {
                                        st_dep_root.wf_draft_deps_preset("root");
                                    },
                                )),
                        ),
                )
                .child(dep_chips)
                .child(when(
                    move || !st_rerun_cond.wf_edit_target_id().get().is_empty(),
                    move || {
                        let st_press = st_rerun_press.clone();
                        let rerun_sig = st_rerun_bg.wf_node_reset_rerun();
                        k::interactive_row("wf-toggle-rerun", move || {
                            st_press.dispatch(DesktopIntent::ToggleWfNodeResetRerun);
                        })
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .bg(move || {
                            if rerun_sig.get() {
                                t::accent().opacity(0.16)
                            } else {
                                t::card_alt()
                            }
                        })
                        .border(px(1.0))
                        .border_color(move || {
                            if rerun_sig.get() {
                                t::accent().opacity(0.5)
                            } else {
                                t::border()
                            }
                        })
                        .child(
                            text(move || {
                                if rerun_sig.get() {
                                    k::sh(
                                        "✓ 保存后立即重跑此节点（已完成的下游默认保留不重跑）"
                                            .to_string(),
                                    )
                                } else {
                                    k::sh("○ 保存后立即重跑此节点".to_string())
                                }
                            })
                            .text_size(px(11.5))
                            .text_color(t::text()),
                        )
                        .into_element()
                    },
                ));

            view()
                .flex_col()
                .h(px(580.0))
                .child(k::modal_header(
                    "动态工作流节点编辑",
                    "版本 CAS 冲突保护 · 批量 ops 单事务原子生效 · 已完成节点保留",
                    move || st_close_hdr.dispatch(DesktopIntent::CloseWfNodeModal),
                    "btn-close-wf-node",
                ))
                .child(
                    view()
                        .flex_1()
                        .h_full()
                        .child(scroll().w_full().h_full().child(fields)),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(20.0))
                        .py(px(14.0))
                        .border_t(px(1.0))
                        .border_color(t::border())
                        .child(when(
                            move || st_busy_ind.wf_busy().get(),
                            || {
                                k::text_label("正在提交事务并唤醒调度器…", 11.5, t::accent_soft())
                                    .into_element()
                            },
                        ))
                        .child(
                            view()
                                .flex_row()
                                .gap(px(8.0))
                                .child(k::btn(
                                    "取消",
                                    k::BtnKind::Secondary,
                                    "btn-cancel-wf-node",
                                    move || {
                                        st_cancel_btn.dispatch(DesktopIntent::CloseWfNodeModal);
                                    },
                                ))
                                .child(k::btn(
                                    "保存并生效",
                                    k::BtnKind::Primary,
                                    "btn-wf-save-node",
                                    move || {
                                        st_save_btn.save_wf_node();
                                    },
                                )),
                        ),
                )
                .into_element()
        },
    )
}

fn wf_remove_modal(st: Store) -> AnyElement {
    let st_dismiss = st.clone();
    k::modal_card(
        st.wf_remove_open(),
        "modal-wf-remove",
        560.0,
        520.0,
        move || st_dismiss.cancel_wf_remove(),
        move || {
            let st_c1 = st.clone();
            let st_c2 = st.clone();
            let st_c3 = st.clone();
            let st_t1 = st.clone();
            let st_p = st.clone();
            view()
                .flex_col()
                .child(k::modal_header(
                    "确认移除工作流节点",
                    "bypass 自动接线预览 · 软删除保留历史审计",
                    move || st_c1.cancel_wf_remove(),
                    "btn-cancel-wf-remove-x",
                ))
                .child(
                    view()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .child(
                            text(move || {
                                k::sh(format!("目标节点：{}", st_t1.wf_remove_target_id().get()))
                            })
                            .text_size(px(13.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t::text()),
                        )
                        .child(k::text_label(
                            "移除后的依赖接线影响（确认前预览）",
                            11.5,
                            t::text_sec(),
                        ))
                        .child(
                            view().w_full().h(px(170.0)).child(
                                scroll().w_full().h_full().child(
                                    k::well().w_full().p(px(12.0)).child(
                                        text(move || k::sh(st_p.wf_remove_preview().get()))
                                            .text_size(px(12.0))
                                            .text_color(t::text())
                                            .select_text(),
                                    ),
                                ),
                            ),
                        )
                        .child(k::text_label(
                            "正在运行中的节点需先取消，不能直接移除。",
                            11.0,
                            t::text_muted(),
                        )),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(20.0))
                        .py(px(14.0))
                        .border_t(px(1.0))
                        .border_color(t::border())
                        .child(view().flex_row().items_center().gap(px(6.0)))
                        .child(
                            view()
                                .flex_row()
                                .gap(px(8.0))
                                .child(k::btn(
                                    "取消",
                                    k::BtnKind::Secondary,
                                    "btn-cancel-wf-remove",
                                    move || {
                                        st_c2.cancel_wf_remove();
                                    },
                                ))
                                .child(k::btn(
                                    "确认移除并接线",
                                    k::BtnKind::Danger,
                                    "btn-wf-confirm-remove",
                                    move || {
                                        st_c3.confirm_wf_remove();
                                    },
                                )),
                        ),
                )
                .into_element()
        },
    )
}

fn rewind_confirm_modal(st: Store) -> AnyElement {
    let st_dismiss = st.clone();
    k::modal_card(
        st.rewind_modal_open(),
        "modal-rewind-confirm",
        520.0,
        380.0,
        move || st_dismiss.cancel_rewind(),
        move || {
            let st_x = st.clone();
            let st_cancel = st.clone();
            let st_confirm = st.clone();
            let st_info = st.clone();
            let st_busy = st.clone();
            view()
            .flex_col()
            .child(k::modal_header(
                "确认回退工作区快照",
                "仅还原工作区文件 · 保留现有 Agent 对话历史以便继续纠偏",
                move || st_x.cancel_rewind(),
                "btn-cancel-rewind-x",
            ))
            .child(
                view()
                    .flex_col()
                    .gap(px(10.0))
                    .p(px(20.0))
                    .child(
                        text(move || {
                            let Some(cp) = st_info.rewind_target_checkpoint().get() else {
                                return k::sh("未选择快照");
                            };
                            let short_th: String = cp.tree_hash.chars().take(12).collect();
                            k::sh(format!(
                                "目标：第 {} 轮前快照（{} · treeHash {}）",
                                cp.attempt,
                                cp.id,
                                if short_th.is_empty() { "—" } else { &short_th }
                            ))
                        })
                        .text_size(px(13.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t::text()),
                    )
                    .child(k::text_label(
                        "执行回退时：如果当前有轮次正在运行，将先中断该轮次；随后还原快照中的文件并清理该快照之后新建的未忽略文件，但不会修改 HEAD、分支、stash 或 Git 暂存区。",
                        12.0,
                        t::text_sec(),
                    ))
                    .child(k::text_label(
                        "Agent 对话上下文保持不变，回退后可直接发送新指令引导修复。",
                        11.5,
                        t::text_muted(),
                    )),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(20.0))
                    .py(px(14.0))
                    .border_t(px(1.0))
                    .border_color(t::border())
                    .child(when(
                        move || st_busy.rewind_busy().get(),
                        || k::text_label("正在中断活跃轮次并还原工作区…", 11.5, t::accent_soft()).into_element(),
                    ))
                    .child(
                        view()
                            .flex_row()
                            .gap(px(8.0))
                            .child(k::btn("取消", k::BtnKind::Secondary, "btn-cancel-rewind", move || {
                                st_cancel.cancel_rewind();
                            }))
                            .child(k::btn("确认回退", k::BtnKind::Danger, "btn-confirm-rewind", move || {
                                st_confirm.confirm_rewind();
                            })),
                    ),
            )
            .into_element()
        },
    )
}

fn fork_confirm_modal(st: Store) -> AnyElement {
    let st_dismiss = st.clone();
    k::modal_card(
        st.fork_modal_open(),
        "modal-fork-confirm",
        560.0,
        480.0,
        move || st_dismiss.cancel_fork(),
        move || {
            let st_x = st.clone();
            let st_cancel = st.clone();
            let st_confirm = st.clone();
            let st_info = st.clone();
            let st_busy = st.clone();
            let st_fields = st.clone();
            view()
                .flex_col()
                .child(k::modal_header(
                    "从快照创建分叉任务",
                    "非破坏性分叉 · 在独立 Git Worktree 还原快照并注入上下文胶囊",
                    move || st_x.cancel_fork(),
                    "btn-cancel-fork-x",
                ))
                .child(
                    view()
                        .flex_col()
                        .gap(px(10.0))
                        .p(px(20.0))
                        .child(
                            text(move || {
                                let Some(cp) = st_info.fork_target_checkpoint().get() else {
                                    return k::sh("未选择快照");
                                };
                                let short_th: String = cp.tree_hash.chars().take(12).collect();
                                k::sh(format!(
                                    "源快照：第 {} 轮前快照（{} · treeHash {}）",
                                    cp.attempt,
                                    cp.id,
                                    if short_th.is_empty() { "—" } else { &short_th }
                                ))
                            })
                            .text_size(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t::text()),
                        )
                        .child(k::text_label(
                            "将在隔离的 Git Worktree 目录中还原该快照并附带截至该轮次的上下文胶囊；原任务的文件、状态与运行中的轮次均不会被中断或修改。",
                            12.0,
                            t::text_sec(),
                        ))
                        .child(k::labeled_text_field(
                            "新任务标题（可选）",
                            st_fields.gates.fork_title,
                            "留空则使用默认分叉标题",
                            "input-fork-title",
                            false,
                            34.0,
                        ))
                        .child(k::labeled_text_field_with(
                            "新指令（可选，填写后将立即启动分叉轮次）",
                            st_fields.gates.fork_prompt,
                            "输入新的修复方向或探索思路；留空则仅创建就绪分叉任务",
                            "input-fork-prompt",
                            true,
                            84.0,
                            |i| i.auto_focus(true),
                        )),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(20.0))
                        .py(px(14.0))
                        .border_t(px(1.0))
                        .border_color(t::border())
                        .child(when(
                            move || st_busy.fork_busy().get(),
                            || {
                                k::text_label(
                                    "正在创建隔离 Worktree 与上下文胶囊…",
                                    11.5,
                                    t::accent_soft(),
                                )
                                .into_element()
                            },
                        ))
                        .child(
                            view()
                                .flex_row()
                                .gap(px(8.0))
                                .child(k::btn(
                                    "取消",
                                    k::BtnKind::Secondary,
                                    "btn-cancel-fork",
                                    move || {
                                        st_cancel.cancel_fork();
                                    },
                                ))
                                .child(k::btn(
                                    "确认分叉",
                                    k::BtnKind::Primary,
                                    "btn-confirm-fork",
                                    move || {
                                        st_confirm.confirm_fork();
                                    },
                                )),
                        ),
                )
                .into_element()
        },
    )
}

fn cancel_confirm_modal(st: Store) -> AnyElement {
    let st_dismiss = st.clone();
    k::modal_card(
        st.cancel_modal_open(),
        "modal-cancel-confirm",
        480.0,
        320.0,
        move || st_dismiss.dismiss_cancel_modal(),
        move || {
            let st_x = st.clone();
            let st_cancel = st.clone();
            let st_confirm = st.clone();
            let st_title = st.clone();
            view()
                .flex_col()
                .child(k::modal_header(
                    "确认取消任务",
                    "此操作将结束当前任务运行并释放租约",
                    move || st_x.dismiss_cancel_modal(),
                    "btn-cancel-confirm-x",
                ))
                .child(
                    view()
                        .flex_col()
                        .gap(px(10.0))
                        .p(px(20.0))
                        .child(
                            text(move || {
                                let title = st_title.cancel_target_title().get();
                                k::sh(format!("目标任务：{}", if title.is_empty() { "当前任务" } else { &title }))
                            })
                            .text_size(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t::text()),
                        )
                        .child(k::text_label(
                            "取消任务将立即停止当前运行、关闭待审批门禁，并释放占用的工作区与设备租约。",
                            12.0,
                            t::text_sec(),
                        ))
                        .child(k::text_label(
                            "如果只是想暂时停下或纠偏，建议优先使用「停止本轮」或「暂停」，按 Esc 可关闭此窗口。",
                            11.5,
                            t::text_muted(),
                        )),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .px(px(20.0))
                        .py(px(14.0))
                        .border_t(px(1.0))
                        .border_color(t::border())
                        .child(k::btn(
                            "返回",
                            k::BtnKind::Secondary,
                            "btn-dismiss-cancel-task",
                            move || {
                                st_cancel.dismiss_cancel_modal();
                            },
                        ))
                        .child(k::btn(
                            "确认取消任务",
                            k::BtnKind::Danger,
                            "btn-confirm-cancel-task",
                            move || {
                                st_confirm.confirm_cancel_task();
                            },
                        )),
                )
                .into_element()
        },
    )
}
