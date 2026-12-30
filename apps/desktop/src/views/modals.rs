use crate::state::Store;
use crate::theme as t;
use crate::ui_kit as k;
use nsh_core::prelude::*;

pub fn all_modals(st: Store) -> Vec<AnyElement> {
    vec![
        super::theme_picker::theme_modal(st.clone()),
        new_task_composer(st.clone()),
        omni_modal(st.clone()),
        draft_mr_modal(st.clone()),
        super::settings::step_up_modal(st.clone()),
        super::pool_mobile::shot_zoom_modal(st),
    ]
}

fn new_task_composer(st: Store) -> AnyElement {
    k::modal_card(
        st.composer_open,
        "modal-new-task",
        720.0,
        820.0,
        move || {
            let st_c1 = st.clone();
            let st_cancel = st.clone();
            let st_submit = st.clone();
            let st_busy = st.clone();
            let st_m = st.clone();
            let st_i = st.clone();
            let st_a = st.clone();
            let st_mode = st.clone();
            let st_iso = st.clone();
            let st_auto = st.clone();
            let st_drv = st.clone();
            let st_ml = st.clone();

            let fields = view()
                .flex_col()
                .gap(px(11.0))
                .p(px(20.0))
                .child(field_label("任务目标 Goal *"))
                .child(
                    k::text_field(
                        st_m.launch_goal,
                        "输入任务目标：背景、约束、验收标准…（原生中文输入法组字安全，⌘↵ 发起）",
                        "input-goal",
                        true,
                        90.0,
                    )
                    .auto_focus(true),
                )
                .child(field_label("工程目录 CWD（留空默认当前目录）"))
                .child(k::text_field(
                    st_i.launch_cwd,
                    "/Users/you/Git/project",
                    "input-cwd",
                    false,
                    34.0,
                ))
                .child(field_label("独立验证命令 Verify Commands（每行或 ; 分隔）"))
                .child(k::text_field(
                    st.launch_verify,
                    "./verify.sh\ncargo test --workspace",
                    "input-verify",
                    true,
                    52.0,
                ))
                .child(field_label("保护路径 Protected Paths（防篡改测试脚本）"))
                .child(k::text_field(
                    st.launch_protected,
                    "verify.sh, guard.spec",
                    "input-protected",
                    false,
                    34.0,
                ))
                .child(option_row(
                    "运行模式",
                    k::select_pills(
                        &[
                            ("autonomy", "自主闭环"),
                            ("workflow", "工作流 DAG"),
                            ("session", "会话"),
                        ],
                        st.launch_mode,
                        move |v| st_mode.launch_mode.set(v),
                        "launch-mode-",
                    ),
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
                        st.launch_iso,
                        move |v| st_iso.launch_iso.set(v),
                        "launch-iso-",
                    ),
                ))
                .child(option_row(
                    "自主级别",
                    k::select_pills(
                        &[("A1", "A1 保守"), ("A2", "A2 标准"), ("A3", "A3 高度自主")],
                        st.launch_auto,
                        move |v| st_auto.launch_auto.set(v),
                        "launch-auto-",
                    ),
                ))
                .child(option_row(
                    "Harness 驱动",
                    k::select_pills(
                        &[("omp-rpc", "omp（主力）"), ("acp", "ACP 协议 Agent")],
                        st.launch_driver,
                        move |v| st_drv.launch_driver.set(v),
                        "launch-driver-",
                    ),
                ))
                .child(k::text_field(
                    st_a.launch_acp_cmd,
                    "自定义 ACP 命令（可选，如 codex-acp；填写后走 acp:<cmd>）",
                    "input-acp-cmd",
                    false,
                    34.0,
                ))
                .child(mobile_launch_section(st_ml));

            view()
                .flex_col()
                .h(px(740.0))
                .child(k::modal_header(
                    "新建 Super-agent 任务",
                    "发送目标，Agent 自主设计、实现、运行独立验证并自修复直至验收通过",
                    move || st_c1.composer_open.set(false),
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
                        .child(view().flex_1().child(when(
                            move || st_busy.launch_busy.get(),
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
                                        st_cancel.composer_open.set(false);
                                    },
                                ))
                                .child(k::btn(
                                    "启动 Super-agent",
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
        .child(view().flex_row().child(k::toggle_btn(
            move || {
                if st_on_lbl.launch_mobile_on.get() {
                    "✓ 已附带移动端构建与 UI 验证".to_string()
                } else {
                    "＋ 附带移动端构建安装与 UI 验证".to_string()
                }
            },
            move || st_on_bg.launch_mobile_on.get(),
            "toggle-launch-mobile",
            move || {
                let cur = st_on_set.launch_mobile_on.get();
                st_on_set.launch_mobile_on.set(!cur);
            },
        )))
        .child(when(
            move || st_cond.launch_mobile_on.get(),
            move || {
                let st_p_set = st_body.clone();
                let st_p_sel = st_body.clone();
                let st_a = st_body.clone();
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(k::select_pills(
                        &[("ios", "iOS"), ("android", "Android")],
                        st_p_sel.launch_mobile_plat,
                        move |v| st_p_set.launch_mobile_plat.set(v),
                        "launch-mplat-",
                    ))
                    .child(
                        k::text_field(
                            st_a.launch_mobile_assert,
                            "断言界面出现的文本（留空仅启动并截图）",
                            "input-launch-mobile-assert",
                            false,
                            32.0,
                        )
                        .flex_1(),
                    )
                    .into_element()
            },
        ))
}

fn field_label(s: &str) -> Text {
    text(s.to_string())
        .text_size(px(11.5))
        .text_color(t::text_sec())
}

fn option_row(label: &str, control: View) -> View {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(field_label(label).w(px(86.0)).flex_none())
        .child(view().flex_1().flex_row().justify_end().child(control))
}

fn omni_modal(st: Store) -> AnyElement {
    k::modal_card(st.omni_open, "modal-omni", 580.0, 480.0, move || {
        let st_c = st.clone();
        let st_cancel = st.clone();
        let st_go = st.clone();
        let st_w_bg = st.clone();
        let st_w_lbl = st.clone();
        let st_w_set = st.clone();
        let st_m = st.clone();
        view()
            .flex_col()
            .h(px(350.0))
            .child(k::modal_header(
                "⌘K 快速派发",
                "一句话交给 Super-agent，自动进入自主验收闭环",
                move || {
                    st_c.omni_open.set(false);
                },
                "btn-close-omni",
            ))
            .child(
                view()
                    .flex_col()
                    .gap(px(12.0))
                    .p(px(20.0))
                    .child(
                        k::text_field(
                            st.omni_goal,
                            "例如：把结算模块超时重试逻辑修好并通过所有测试…",
                            "input-omni-goal",
                            true,
                            74.0,
                        )
                        .auto_focus(true),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(field_label("模式"))
                            .child(k::select_pills(
                                &[
                                    ("autonomy", "自主闭环"),
                                    ("workflow", "工作流"),
                                    ("session", "会话"),
                                ],
                                st.omni_mode,
                                move |v| st_m.omni_mode.set(v),
                                "omni-mode-",
                            )),
                    )
                    .child(k::text_field(
                        st.launch_cwd,
                        "工程目录（可选，留空继承当前任务或默认目录）",
                        "input-omni-cwd",
                        false,
                        34.0,
                    ))
                    .child(view().flex_row().child(k::toggle_btn(
                        move || {
                            if st_w_lbl.omni_warroom.get() {
                                "✓ 同时提示 Tern 作战室命令".to_string()
                            } else {
                                "＋ 同时提示 Tern 作战室命令".to_string()
                            }
                        },
                        move || st_w_bg.omni_warroom.get(),
                        "toggle-omni-warroom",
                        move || {
                            let v = st_w_set.omni_warroom.get();
                            st_w_set.omni_warroom.set(!v);
                        },
                    )))
                    .child(
                        view()
                            .flex_row()
                            .justify_end()
                            .gap(px(8.0))
                            .child(k::btn_small(
                                "取消",
                                k::BtnKind::Secondary,
                                "btn-cancel-omni",
                                move || {
                                    st_cancel.omni_open.set(false);
                                },
                            ))
                            .child(k::btn(
                                "立即派发",
                                k::BtnKind::Primary,
                                "btn-launch-omni",
                                move || {
                                    st_go.launch_omni();
                                },
                            )),
                    ),
            )
            .into_element()
    })
}

fn draft_mr_modal(st: Store) -> AnyElement {
    k::modal_card(
        st.mr_draft_open,
        "modal-draft-mr",
        580.0,
        600.0,
        move || {
            let st_c = st.clone();
            let st_cancel = st.clone();
            let st_go = st.clone();
            let st_res = st.clone();
            let st_col = st.clone();
            view()
                .flex_col()
                .h(px(480.0))
                .child(k::modal_header(
                    "创建 Draft MR",
                    "基于当前 GitLab 项目与源/目标分支创建合并请求草稿",
                    move || {
                        st_c.mr_draft_open.set(false);
                    },
                    "btn-close-draft-mr",
                ))
                .child(
                    view()
                        .flex_col()
                        .gap(px(11.0))
                        .p(px(20.0))
                        .child(field_label("源分支 Source Branch"))
                        .child(k::text_field(
                            st.mr_draft_source,
                            "feature/my-branch",
                            "input-mr-source",
                            false,
                            34.0,
                        ))
                        .child(field_label("目标分支 Target Branch"))
                        .child(k::text_field(
                            st.mr_draft_target,
                            "main",
                            "input-mr-target",
                            false,
                            34.0,
                        ))
                        .child(field_label("标题"))
                        .child(k::text_field(
                            st.mr_draft_title,
                            "Draft: 优化结算重试逻辑",
                            "input-mr-title",
                            false,
                            34.0,
                        ))
                        .child(field_label("描述"))
                        .child(k::text_field(
                            st.mr_draft_desc,
                            "变更说明、验证证据与影响面…",
                            "input-mr-desc",
                            true,
                            90.0,
                        ))
                        .child(
                            text(move || k::sh(st_res.mr_draft_result.get()))
                                .text_size(px(11.5))
                                .text_color(move || {
                                    if st_col.mr_draft_result.get().starts_with("创建失败") {
                                        t::bad()
                                    } else {
                                        t::ok()
                                    }
                                }),
                        )
                        .child(
                            view()
                                .flex_row()
                                .justify_end()
                                .gap(px(8.0))
                                .child(k::btn_small(
                                    "关闭",
                                    k::BtnKind::Secondary,
                                    "btn-close-draft-mr-2",
                                    move || {
                                        st_cancel.mr_draft_open.set(false);
                                    },
                                ))
                                .child(k::btn(
                                    "创建 Draft MR",
                                    k::BtnKind::Primary,
                                    "btn-create-draft-mr",
                                    move || {
                                        st_go.create_draft_mr();
                                    },
                                )),
                        ),
                )
                .into_element()
        },
    )
}
