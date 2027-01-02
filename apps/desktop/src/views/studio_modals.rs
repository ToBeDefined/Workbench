use crate::state::Store;
use crate::state::studio_bridge::StudioTextInput;
use crate::theme as t;
use crate::ui_copy;
use crate::ui_kit as k;
use nsh_core::prelude::*;
use workstation_desktop_core::ModalKind;
use workstation_domain::MergeResolution;

pub fn studio_modals(st: Store) -> Vec<AnyElement> {
    studio_modals_for_window(st, "main")
}

pub fn studio_modals_for_window(st: Store, window_id: &str) -> Vec<AnyElement> {
    let win = window_id.to_string();
    vec![
        save_as_modal(st.clone(), win.clone()),
        publish_modal(st.clone(), win.clone()),
        launch_modal(st.clone(), win.clone()),
        apply_confirm_modal(st.clone(), win.clone()),
        remove_node_modal(st.clone(), win.clone()),
        cancel_live_node_modal(st.clone(), win.clone()),
        discard_modal(st.clone(), win.clone()),
        merge_conflict_modal(st, win),
    ]
}

fn footer_row(children: Vec<AnyElement>) -> View {
    view()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(8.0))
        .px(px(20.0))
        .py(px(14.0))
        .border_t(px(1.0))
        .border_color(t::hairline())
        .children(children)
}

fn save_as_modal(st: Store, win: String) -> AnyElement {
    let st_open = st.clone();
    let win_for_open = win.clone();
    let st_dismiss = st.clone();
    let win_dismiss = win.clone();
    k::modal_card(
        move || st_open.studio_is_modal_open_for(ModalKind::SaveAs, &win_for_open),
        "modal-studio-save-as",
        600.0,
        620.0,
        move || st_dismiss.studio_close_modal_in_window(ModalKind::SaveAs, &win_dismiss),
        {
            let cb = st.clone();
            let win_b = win.clone();
            move || save_as_body(cb.clone(), win_b.clone()).into_element()
        },
    )
}

fn save_as_body(st: Store, win: String) -> View {
    let s = st.wf_studio.clone();
    let close_win = win.clone();
    let cancel_win = win.clone();
    view()
        .flex_col()
        .h(px(580.0))
        .child(k::modal_header("保存为工作流模板", "模板与具体任务解耦，保存后可在新建任务或编排画布中复用", {
            let c = st.clone(); move || c.studio_close_modal_in_window(ModalKind::SaveAs, &close_win)
        }, "studio-save-as-close"))
        .child(
            view().flex_1().h_full().child(
                scroll().w_full().h_full().child(
                    view()
                        .flex_col()
                        .gap(px(11.0))
                        .p(px(20.0))
                        .child(k::labeled_text_field(
                            "模板名称 *",
                            s.save_as_name,
                            "例如：iOS 特性交付标准流水线",
                            "studio-input-save-name",
                            false,
                            35.0,
                        ))
                        .child(
                            view().flex_col().gap(px(5.0))
                                .child(k::field_label(ui_copy::STUDIO_MODAL_SAVE_CATEGORY))
                                .child(k::select_pills(
                                    &[("custom", "自定义"), ("delivery", "交付"), ("ios", "iOS"), ("android", "Android"), ("fullstack", "多仓"), ("review", "审查")],
                                    s.save_as_cat.read_only(),
                                    {
                                        let c = st.clone(); move |v| c.studio_set_text_input(StudioTextInput::SaveAsCat, &v.to_string())
                                    },
                                    "studio-save-cat-",
                                )),
                        )
                        .child(k::labeled_text_field(
                            ui_copy::STUDIO_MODAL_SAVE_DESC,
                            s.save_as_desc,
                            "说明这条工作流适合什么场景、节点如何协作、有哪些前置约定",
                            "studio-input-save-desc",
                            true,
                            60.0,
                        ))
                        .child(k::labeled_text_field(
                            ui_copy::STUDIO_MODAL_SAVE_TAGS,
                            s.save_as_tags,
                            "例如：iOS, 独立验收, 并行审查",
                            "studio-input-save-tags",
                            false,
                            34.0,
                        ))
                        .child(
                            k::toggle_btn(
                                {
                                    let sig = s.save_as_publish;
                                    move || if sig.get() { "立即发布为不可变 v1（需预检无错误）" } else { "仅保存草稿（稍后再发布）" }
                                },
                                {
                                    let sig = s.save_as_publish; move || sig.get()
                                },
                                "studio-save-publish-toggle",
                                {
                                    let c = st.clone(); move || c.studio_toggle_form_bool("save_as_publish")
                                },
                            )
                            .self_start(),
                        )
                        .child(k::text_label("内置模板为只读基准：在内置模板上修改后保存，会自动另存为你的专属模板，绝不污染内置默认配置。", 11.0, t::text_muted())),
                ),
            ),
        )
        .child(footer_row(vec![
            k::btn_small("取消", k::BtnKind::Secondary, "studio-save-as-cancel", {
                let c = st.clone(); move || c.studio_close_modal_in_window(ModalKind::SaveAs, &cancel_win)
            }).into_element(),
            k::btn_small_dyn(
                {
                    let sig = s.save_as_publish;
                    move || if sig.get() { k::sh("保存并发布 v1") } else { k::sh("保存为草稿") }
                },
                k::BtnKind::Primary,
                "studio-confirm-save-as",
                {
                    let c = st.clone(); move || c.studio_confirm_save_as()
                },
            )
            .into_element(),
        ]))
}

fn publish_modal(st: Store, win: String) -> AnyElement {
    let st_open = st.clone();
    let win_for_open = win.clone();
    let st_dismiss = st.clone();
    let win_dismiss = win.clone();
    k::modal_card(
        move || st_open.studio_is_modal_open_for(ModalKind::Publish, &win_for_open),
        "modal-studio-publish",
        580.0,
        620.0,
        move || st_dismiss.studio_close_modal_in_window(ModalKind::Publish, &win_dismiss),
        {
            let cb = st.clone();
            let win_b = win.clone();
            move || publish_body(cb.clone(), win_b.clone()).into_element()
        },
    )
}

fn publish_body(st: Store, win: String) -> View {
    let s = st.wf_studio.clone();
    let close_win = win.clone();
    let cancel_win = win.clone();
    view()
        .flex_col()
        .h(px(580.0))
        .child(k::modal_header(
            "发布模板新版本",
            "生成不可变版本快照（每模板保留最近 50 版）；已运行任务不会被改动",
            {
                let c = st.clone();
                move || c.studio_close_modal_in_window(ModalKind::Publish, &close_win)
            },
            "studio-publish-close",
        ))
        .child(
            view().flex_1().h_full().child(
                scroll().w_full().h_full().child(
                    view()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .child(
                            text({
                                let s = s.clone();
                                move || {
                                    k::sh(format!(
                                        "即将发布版本：v{}（当前已发布版本：v{}）",
                                        s.current_tpl_head_version.get() + 1,
                                        s.current_tpl_head_version.get()
                                    ))
                                }
                            })
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t::accent_soft()),
                        )
                        .child(
                            view()
                                .flex_col()
                                .gap(px(5.0))
                                .p(px(11.0))
                                .rounded(px(9.0))
                                .bg(t::well())
                                .child(k::field_label("相对上一发布版本的差异"))
                                .child(each(
                                    {
                                        let c = st.clone();
                                        move || c.studio_publish_diff_lines()
                                    },
                                    |l: &String| l.clone(),
                                    |item: ReadSignal<String>, _| -> AnyElement {
                                        text(move || k::sh(item.get()))
                                            .text_size(px(11.2))
                                            .text_color(t::text_sec())
                                            .into_element()
                                    },
                                )),
                        )
                        .child(k::labeled_text_field(
                            ui_copy::STUDIO_MODAL_PUBLISH_NOTE,
                            s.publish_note,
                            "例如：增加安全扫描并行分支，调整验收自动重试为 2 次",
                            "studio-input-publish-note",
                            true,
                            64.0,
                        )),
                ),
            ),
        )
        .child(footer_row(vec![
            k::btn_small("取消", k::BtnKind::Secondary, "studio-publish-cancel", {
                let c = st.clone();
                move || c.studio_close_modal_in_window(ModalKind::Publish, &cancel_win)
            })
            .into_element(),
            k::btn_small(
                "确认发布版本",
                k::BtnKind::Primary,
                "studio-confirm-publish",
                {
                    let c = st.clone();
                    move || c.studio_confirm_publish()
                },
            )
            .into_element(),
        ]))
}

fn launch_modal(st: Store, win: String) -> AnyElement {
    let st_open = st.clone();
    let win_for_open = win.clone();
    let st_dismiss = st.clone();
    let win_dismiss = win.clone();
    k::modal_card(
        move || st_open.studio_is_modal_open_for(ModalKind::Launch, &win_for_open),
        "modal-studio-launch",
        660.0,
        620.0,
        move || st_dismiss.studio_close_modal_in_window(ModalKind::Launch, &win_dismiss),
        {
            let cb = st.clone();
            let win_b = win.clone();
            move || launch_body(cb.clone(), win_b.clone()).into_element()
        },
    )
}

fn launch_body(st: Store, win: String) -> View {
    let s = st.wf_studio.clone();
    let close_win = win.clone();
    let cancel_win = win.clone();
    view()
        .flex_col()
        .h(px(580.0))
        .child(k::modal_header("以此图新建工作流任务", ui_copy::STUDIO_MODAL_LAUNCH_SUBTITLE, {
            let c = st.clone(); move || c.studio_close_modal_in_window(ModalKind::Launch, &close_win)
        }, "studio-launch-close"))
        .child(
            view().flex_1().h_full().child(
                scroll().w_full().h_full().child(
                    view()
                        .flex_col()
                        .gap(px(11.0))
                        .p(px(20.0))
                        .child(k::labeled_text_field(
                            ui_copy::STUDIO_MODAL_LAUNCH_GOAL,
                            s.launch_goal,
                            "例如：为订单详情页新增优惠券叠加计算并通过 iOS 模拟器验收",
                            "studio-launch-goal",
                            true,
                            74.0,
                        ))
                        .child(
                            view().flex_row().gap(px(12.0))
                                .child(
                                    k::labeled_text_field(
                                        ui_copy::STUDIO_MODAL_LAUNCH_CWD,
                                        s.launch_cwd,
                                        "/Users/you/Git/project",
                                        "studio-launch-cwd",
                                        false,
                                        34.0,
                                    )
                                    .flex_1(),
                                )
                                .child(
                                    k::labeled_text_field(
                                        "预算上限 USD（可选）",
                                        s.launch_budget,
                                        "例如 20",
                                        "studio-launch-budget",
                                        false,
                                        34.0,
                                    )
                                    .w(px(170.0)),
                                ),
                        )
                        .child(k::labeled_text_field(
                            ui_copy::STUDIO_MODAL_LAUNCH_VERIFY,
                            s.launch_verify,
                            "cargo test\n./verify.sh",
                            "studio-launch-verify",
                            true,
                            58.0,
                        ))
                        .child(
                            view().flex_col().gap(px(5.0))
                                .child(k::field_label("父工作区隔离模式（子节点默认 in-place 共享父集成目录以传递代码成果）"))
                                .child(k::select_pills(
                                    &[("in-place", "原地/共享"), ("auto", "自动"), ("worktree", "独立 worktree"), ("pool", "目录池")],
                                    s.launch_iso.read_only(),
                                    { let c = st.clone(); move |v| c.studio_set_text_input(StudioTextInput::LaunchIso, &v.to_string()) },
                                    "studio-liso-",
                                )),
                        )
                        .child(
                            view().flex_row().gap(px(14.0)).items_end()
                                .child(view().flex_col().gap(px(5.0))
                                    .child(k::field_label("自治档位"))
                                    .child(k::select_pills(
                                        &[("A1", "A1"), ("A2", "A2"), ("A3", "A3")],
                                        s.launch_auto.read_only(),
                                        { let c = st.clone(); move |v| c.studio_set_text_input(StudioTextInput::LaunchAuto, &v.to_string()) },
                                        "studio-lauto-",
                                    )))
                                .child(view().flex_col().gap(px(5.0))
                                    .child(k::field_label("父级 Harness"))
                                    .child(super::shell::driver_picker(
                                        st.clone(),
                                        { let c = st.clone(); move || c.studio_driver_options(false) },
                                        s.launch_driver.read_only(),
                                        { let c = st.clone(); move |v| c.studio_set_text_input(StudioTextInput::LaunchDriver, &v.to_string()) },
                                        "studio-ldrv-",
                                    ))),
                        )
                        .child(
                            k::toggle_btn(
                                { let sig = s.launch_autostart; move || if sig.get() { "创建后立即启动执行（推荐）" } else { "仅创建任务，暂不启动" } },
                                { let sig = s.launch_autostart; move || sig.get() },
                                "studio-launch-autostart",
                                { let c = st.clone(); move || c.studio_toggle_form_bool("launch_autostart") },
                            )
                            .self_start(),
                        ),
                ),
            ),
        )
        .child(footer_row(vec![
            k::btn_small("取消", k::BtnKind::Secondary, "studio-launch-cancel", {
                let c = st.clone(); move || c.studio_close_modal_in_window(ModalKind::Launch, &cancel_win)
            }).into_element(),
            k::btn_small_dyn(
                { let sig = s.launch_autostart; move || if sig.get() { k::sh("创建并启动任务") } else { k::sh("创建任务") } },
                k::BtnKind::Primary,
                "studio-confirm-launch",
                { let c = st.clone(); move || c.studio_confirm_launch() },
            ).into_element(),
        ]))
}

fn apply_confirm_modal(st: Store, win: String) -> AnyElement {
    let st_open = st.clone();
    let win_for_open = win.clone();
    let st_dismiss = st.clone();
    let win_dismiss = win.clone();
    k::modal_card(
        move || st_open.studio_is_modal_open_for(ModalKind::ApplyConfirm, &win_for_open),
        "modal-studio-apply",
        640.0,
        620.0,
        move || st_dismiss.studio_close_modal_in_window(ModalKind::ApplyConfirm, &win_dismiss),
        {
            let cb = st.clone();
            let win_b = win.clone();
            move || apply_body(cb.clone(), win_b.clone()).into_element()
        },
    )
}

fn apply_body(st: Store, win: String) -> View {
    let s = st.wf_studio.clone();
    let close_win = win.clone();
    let cancel_win = win.clone();
    view()
        .flex_col()
        .h(px(580.0))
        .child(k::modal_header("确认应用图变更到实例", ui_copy::STUDIO_MODAL_APPLY_SUBTITLE, {
            let c = st.clone(); move || c.studio_close_modal_in_window(ModalKind::ApplyConfirm, &close_win)
        }, "studio-apply-close"))
        .child(
            view().flex_1().h_full().child(
                scroll().w_full().h_full().child(
                    view()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(20.0))
                        .child(
                            scroll().h(px(220.0)).w_full().child(
                                view()
                                    .p(px(11.0))
                                    .rounded(px(9.0))
                                    .bg(t::well())
                                    .child(text({
                                        let sig = s.apply_summary_text;
                                        move || k::sh(sig.get())
                                    }).text_size(px(11.5)).line_height(px(17.0)).text_color(t::text()).w_full()),
                            ),
                        )
                        .child(
                            view().flex_row().gap(px(8.0))
                                .child(k::toggle_btn("重跑参数已修改的已完成节点", {
                                    let sig = s.apply_reset_changed_done; move || sig.get()
                                }, "studio-apply-reset-done", {
                                    let c = st.clone(); move || c.studio_toggle_form_bool("apply_reset_changed_done")
                                }))
                                .child(k::toggle_btn("连带重跑受影响下游已完成节点", {
                                    let sig = s.apply_reset_downstream; move || sig.get()
                                }, "studio-apply-reset-downstream", {
                                    let c = st.clone(); move || c.studio_toggle_form_bool("apply_reset_downstream")
                                })),
                        )
                        .child(k::text_label("已完成且未勾选重跑的节点会保留成果与摘要（Continue-after-Done）；正在运行的受影响节点仅在你点击确认后才取消并重新调度。", 11.0, t::text_muted())),
                ),
            ),
        )
        .child(footer_row(vec![
            k::btn_small("取消", k::BtnKind::Secondary, "studio-apply-cancel", {
                let c = st.clone(); move || c.studio_close_modal_in_window(ModalKind::ApplyConfirm, &cancel_win)
            }).into_element(),
            k::btn_small("确认应用", k::BtnKind::Primary, "studio-confirm-apply", {
                let c = st.clone(); move || c.studio_confirm_apply_modal()
            }).into_element(),
        ]))
}

fn remove_node_modal(st: Store, win: String) -> AnyElement {
    let st_open = st.clone();
    let win_for_open = win.clone();
    let st_dismiss = st.clone();
    let win_dismiss = win.clone();
    k::modal_card(
        move || st_open.studio_is_modal_open_for(ModalKind::RemoveNode, &win_for_open),
        "modal-studio-remove-node",
        600.0,
        520.0,
        move || st_dismiss.studio_close_modal_in_window(ModalKind::RemoveNode, &win_dismiss),
        {
            let cb = st.clone();
            let win_b = win.clone();
            move || remove_body(cb.clone(), win_b.clone()).into_element()
        },
    )
}

fn remove_body(st: Store, win: String) -> View {
    let s = st.wf_studio.clone();
    let close_win = win.clone();
    let cancel_win = win.clone();
    view()
        .flex_col()
        .child(k::modal_header("确认从画布移除节点", "本地画布移除后不会立即改动线上任务；实例模式需点击「保存/运行」、模板模式需「发布」后生效", {
            let c = st.clone(); move || c.studio_close_modal_in_window(ModalKind::RemoveNode, &close_win)
        }, "studio-remove-close"))
        .child(
            view()
                .p(px(20.0))
                .child(
                    scroll().max_h(px(300.0)).w_full().child(
                        view()
                            .p(px(12.0))
                            .rounded(px(9.0))
                            .bg(t::well())
                            .child(text({
                                let sig = s.remove_node_preview;
                                move || k::sh(sig.get())
                            }).text_size(px(12.0)).line_height(px(18.0)).text_color(t::text()).w_full()),
                    ),
                ),
        )
        .child(footer_row(vec![
            k::btn_small("取消", k::BtnKind::Secondary, "studio-remove-cancel", {
                let c = st.clone(); move || c.studio_close_modal_in_window(ModalKind::RemoveNode, &cancel_win)
            }).into_element(),
            k::btn_small("确认从画布移除", k::BtnKind::Danger, "studio-confirm-remove-node", {
                let c = st.clone(); move || c.studio_confirm_remove_node()
            }).into_element(),
        ]))
}

fn cancel_live_node_modal(st: Store, win: String) -> AnyElement {
    let st_open = st.clone();
    let win_for_open = win.clone();
    let st_dismiss = st.clone();
    let win_dismiss = win.clone();
    k::modal_card(
        move || st_open.studio_is_modal_open_for(ModalKind::CancelLiveNode, &win_for_open),
        "modal-studio-cancel-node",
        540.0,
        420.0,
        move || st_dismiss.studio_close_modal_in_window(ModalKind::CancelLiveNode, &win_dismiss),
        {
            let cb = st.clone();
            let win_b = win.clone();
            move || cancel_live_node_body(cb.clone(), win_b.clone()).into_element()
        },
    )
}

fn cancel_live_node_body(st: Store, win: String) -> View {
    let s = st.wf_studio.clone();
    let close_win = win.clone();
    let cancel_win = win.clone();
    view()
        .flex_col()
        .child(k::modal_header(
            "确认取消运行中的节点",
            "取消操作会立即中止该节点当前执行，节点将进入已取消待恢复态（可随时重新运行）",
            {
                let c = st.clone();
                move || c.studio_close_modal_in_window(ModalKind::CancelLiveNode, &close_win)
            },
            "studio-cancel-node-close",
        ))
        .child(
            view().p(px(20.0)).child(
                view()
                    .p(px(12.0))
                    .rounded(px(9.0))
                    .bg(t::well())
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        text({
                            let title_sig = s.cancel_node_title;
                            move || k::sh(format!("目标节点：{}", title_sig.get()))
                        })
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t::text()),
                    )
                    .child(k::text_label(
                        "下游依赖该节点的步骤将暂停等待，直至你重新运行或手动调整编排图。",
                        11.5,
                        t::text_sec(),
                    )),
            ),
        )
        .child(footer_row(vec![
            k::btn_small(
                "返回",
                k::BtnKind::Secondary,
                "studio-cancel-node-cancel",
                {
                    let c = st.clone();
                    move || c.studio_close_modal_in_window(ModalKind::CancelLiveNode, &cancel_win)
                },
            )
            .into_element(),
            k::btn_small(
                "确认取消运行",
                k::BtnKind::Danger,
                "studio-confirm-cancel-node",
                {
                    let c = st.clone();
                    move || c.studio_confirm_cancel_live_node()
                },
            )
            .into_element(),
        ]))
}

fn discard_modal(st: Store, win: String) -> AnyElement {
    let st_open = st.clone();
    let win_for_open = win.clone();
    let st_dismiss = st.clone();
    let win_dismiss = win.clone();
    k::modal_card(
        move || st_open.studio_is_modal_open_for(ModalKind::Discard, &win_for_open),
        "modal-studio-discard",
        560.0,
        520.0,
        move || st_dismiss.studio_close_modal_in_window(ModalKind::Discard, &win_dismiss),
        {
            let cb = st.clone();
            let win_b = win.clone();
            move || discard_body(cb.clone(), win_b.clone()).into_element()
        },
    )
}

fn discard_body(st: Store, win: String) -> View {
    let close_win = win.clone();
    let cancel_win = win.clone();
    view()
        .flex_col()
        .child(k::modal_header("存在未保存的画布更改", "切换模板、实例或新建前，请选择如何处理当前画布上的修改", {
            let c = st.clone(); move || c.studio_close_modal_in_window(ModalKind::Discard, &close_win)
        }, "studio-discard-close"))
        .child(
            view()
                .p(px(20.0))
                .child(k::text_label("保存草稿会把当前画布写入模板草稿箱（不改动已发布版本，也不影响运行中的任务）；若希望直接丢弃本地更改请选择「放弃更改」。", 12.0, t::text_sec())),
        )
        .child(footer_row(vec![
            k::btn_small("取消", k::BtnKind::Ghost, "studio-discard-cancel", {
                let c = st.clone(); move || c.studio_close_modal_in_window(ModalKind::Discard, &cancel_win)
            }).into_element(),
            k::btn_small("放弃更改", k::BtnKind::Secondary, "studio-discard-confirm", {
                let c = st.clone(); move || c.run_studio_confirmed_pending_action(false)
            }).into_element(),
            k::btn_small("保存草稿并继续", k::BtnKind::Primary, "studio-discard-save-continue", {
                let c = st.clone(); move || c.run_studio_confirmed_pending_action(true)
            }).into_element(),
        ]))
}

fn merge_conflict_modal(st: Store, win: String) -> AnyElement {
    let st_open = st.clone();
    let win_open = win.clone();
    let st_dismiss = st.clone();
    k::modal_card(
        move || st_open.studio_is_modal_open_for(ModalKind::MergeConflict, &win_open),
        "modal-studio-merge-conflict",
        700.0,
        620.0,
        move || st_dismiss.studio_close_modal_core(ModalKind::MergeConflict),
        {
            let cb = st.clone();
            move || merge_conflict_body(cb.clone()).into_element()
        },
    )
}

fn merge_conflict_body(st: Store) -> View {
    let rows = each(
        {
            let c = st.clone();
            move || c.studio_merge_conflict_rows()
        },
        |r: &crate::state::studio_bridge::StudioMergeRowVm| r.key.clone(),
        {
            let c = st.clone();
            move |item: ReadSignal<crate::state::studio_bridge::StudioMergeRowVm>,
                  _|
                  -> AnyElement {
                let r = item.get();
                let key_l = r.key.clone();
                let key_r = r.key.clone();
                let key_k = r.key.clone();
                let key_d = r.key.clone();
                let conflict_kind = r.kind;
                let card_body = view()
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(10.0))
                    .bg(t::well())
                    .border(px(1.0))
                    .border_color(t::border())
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                text(k::sh(r.title.clone()))
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t::text()),
                            )
                            .child(k::text_label(r.kind_label.clone(), 10.5, t::warn())),
                    )
                    .child(
                        text(k::sh(r.detail_text.clone()))
                            .text_size(px(11.2))
                            .text_color(t::text_sec())
                            .w_full(),
                    );
                let buttons = match conflict_kind {
                    crate::state::studio_bridge::MergeConflictKind::Field => view()
                        .flex_row()
                        .gap(px(8.0))
                        .mt(px(4.0))
                        .child(k::btn_small(
                            "采用本地",
                            k::BtnKind::Primary,
                            &format!("studio-merge-local-{}", safe_key(&key_l)),
                            {
                                let c = c.clone();
                                move || c.studio_resolve_merge(&key_l, MergeResolution::UseLocal)
                            },
                        ))
                        .child(k::btn_small(
                            "采用线上",
                            k::BtnKind::Secondary,
                            &format!("studio-merge-remote-{}", safe_key(&key_r)),
                            {
                                let c = c.clone();
                                move || c.studio_resolve_merge(&key_r, MergeResolution::UseRemote)
                            },
                        )),
                    crate::state::studio_bridge::MergeConflictKind::DeleteEdit => view()
                        .flex_row()
                        .gap(px(8.0))
                        .mt(px(4.0))
                        .child(k::btn_small(
                            "保留节点（不删）",
                            k::BtnKind::Ok,
                            &format!("studio-merge-keep-{}", safe_key(&key_k)),
                            {
                                let c = c.clone();
                                move || c.studio_resolve_merge(&key_k, MergeResolution::KeepNode)
                            },
                        ))
                        .child(k::btn_small(
                            "确认删除",
                            k::BtnKind::Danger,
                            &format!("studio-merge-del-{}", safe_key(&key_d)),
                            {
                                let c = c.clone();
                                move || c.studio_resolve_merge(&key_d, MergeResolution::DeleteNode)
                            },
                        )),
                    crate::state::studio_bridge::MergeConflictKind::GraphValidation => view()
                        .flex_row()
                        .gap(px(8.0))
                        .mt(px(4.0))
                        .child(k::btn_small(
                            "采用本地连线",
                            k::BtnKind::Primary,
                            &format!("studio-merge-deps-local-{}", safe_key(&key_l)),
                            {
                                let c = c.clone();
                                move || c.studio_resolve_merge(&key_l, MergeResolution::UseLocal)
                            },
                        ))
                        .child(k::btn_small(
                            "采用线上连线",
                            k::BtnKind::Secondary,
                            &format!("studio-merge-deps-remote-{}", safe_key(&key_r)),
                            {
                                let c = c.clone();
                                move || c.studio_resolve_merge(&key_r, MergeResolution::UseRemote)
                            },
                        )),
                };
                card_body.child(buttons).into_element()
            }
        },
    );

    view()
        .flex_col()
        .h(px(580.0))
        .child(k::modal_header(
            "三方合并冲突裁决",
            ui_copy::STUDIO_MODAL_MERGE_SUBTITLE,
            {
                let c = st.clone();
                move || c.studio_close_modal_core(ModalKind::MergeConflict)
            },
            "studio-merge-close",
        ))
        .child(
            view().flex_1().h_full().w_full().p(px(18.0)).child(
                scroll()
                    .w_full()
                    .h_full()
                    .child(view().flex_col().gap(px(10.0)).w_full().child(rows)),
            ),
        )
        .child(footer_row(vec![
            k::btn_small(
                "暂不合并，保留本地画布",
                k::BtnKind::Secondary,
                "studio-merge-cancel",
                {
                    let c = st.clone();
                    move || c.studio_close_modal_core(ModalKind::MergeConflict)
                },
            )
            .into_element(),
        ]))
}

fn safe_key(k: &str) -> String {
    k.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

pub fn composer_workflow_tpl_picker(st: Store) -> View {
    let s = st.wf_studio.clone();
    let chips = each(
        {
            let sig = s.templates;
            move || sig.get().into_iter().take(8).collect::<Vec<_>>()
        },
        |t: &crate::types::WorkflowTemplateSummary| t.id.clone(),
        {
            let cb = st.clone();
            move |item: ReadSignal<crate::types::WorkflowTemplateSummary>, _| -> AnyElement {
                let t = item.get();
                let tid = t.id.clone();
                let tid_cmp = t.id.clone();
                let name = if t.name.chars().count() > 8 {
                    format!("{}…", t.name.chars().take(8).collect::<String>())
                } else {
                    t.name.clone()
                };
                let sig_choice = cb.launch_tpl_choice();
                let tid_sel = t.id.clone();
                let tid_press = tid.clone();
                k::interactive_row(&format!("studio-composer-tpl-{}", tid), {
                    let c = cb.clone();
                    move || c.studio_pick_composer_tpl(&tid_press)
                })
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(7.0))
                .border(px(1.0))
                .selected(move || sig_choice.get() == tid_sel)
                .bg(move || {
                    if sig_choice.get() == tid_cmp {
                        t::accent().opacity(0.2)
                    } else {
                        t::card()
                    }
                })
                .border_color(move || {
                    if sig_choice.get() == t.id {
                        t::accent()
                    } else {
                        t::border()
                    }
                })
                .child(
                    text(name)
                        .text_size(px(10.8))
                        .text_color(t::text_sec())
                        .number_of_lines(1),
                )
                .into_element()
            }
        },
    );

    view()
        .flex_col()
        .gap(px(7.0))
        .p(px(11.0))
        .rounded(px(10.0))
        .bg(t::well())
        .border(px(1.0))
        .border_color(t::border())
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(k::field_label(
                    "工作流蓝图（选择模板或在编排工坊自定义 DAG）",
                ))
                .child(k::btn_small(
                    "在编排工坊设计 DAG →",
                    k::BtnKind::Secondary,
                    "btn-composer-open-studio-design",
                    {
                        let c = st.clone();
                        move || c.studio_design_from_composer()
                    },
                )),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(5.0))
                .items_center()
                .child(k::toggle_btn(
                    "标准双阶段默认",
                    {
                        let sig = st.launch_tpl_choice();
                        move || sig.get().is_empty()
                    },
                    "studio-composer-tpl-default",
                    {
                        let c = st.clone();
                        move || c.studio_clear_launch_tpl_choice()
                    },
                ))
                .child(chips),
        )
}
