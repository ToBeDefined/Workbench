use crate::state::Store;
use crate::studio_model as m;
use crate::theme as t;
use crate::ui_kit as k;
use nsh_core::prelude::*;

use super::workflow_studio::{dyn_btn, field_label};

pub fn studio_modals(st: Store) -> Vec<AnyElement> {
    vec![
        save_as_modal(st.clone()),
        publish_modal(st.clone()),
        launch_modal(st.clone()),
        apply_confirm_modal(st.clone()),
        remove_node_modal(st.clone()),
        discard_modal(st),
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

fn save_as_modal(st: Store) -> AnyElement {
    k::modal_card(st.wf_studio.save_as_open, "modal-studio-save-as", 600.0, 760.0, {
        let cb = st.clone();
        move || save_as_body(cb.clone()).into_element()
    })
}

fn save_as_body(st: Store) -> View {
    let s = st.wf_studio.clone();
    view()
        .flex_col()
        .child(k::modal_header("保存为工作流模板", "模板与具体任务解耦，保存后可在新建任务或编排画布中复用", {
            let sig = s.save_as_open; move || sig.set(false)
        }, "studio-save-as-close"))
        .child(
            view()
                .flex_col()
                .gap(px(11.0))
                .p(px(20.0))
                .child(
                    view().flex_col().gap(px(5.0))
                        .child(field_label("模板名称 *"))
                        .child(k::text_field(s.save_as_name, "例如：iOS 特性交付标准流水线", "studio-input-save-name", false, 35.0)),
                )
                .child(
                    view().flex_col().gap(px(5.0))
                        .child(field_label("分类 category"))
                        .child(k::select_pills(
                            &[("custom", "自定义"), ("delivery", "交付"), ("ios", "iOS"), ("android", "Android"), ("fullstack", "多仓"), ("review", "审查")],
                            s.save_as_cat,
                            {
                                let sig = s.save_as_cat; move |v| sig.set(v)
                            },
                            "studio-save-cat-",
                        )),
                )
                .child(
                    view().flex_col().gap(px(5.0))
                        .child(field_label("描述 description"))
                        .child(k::text_field(s.save_as_desc, "说明这条工作流适合什么场景、节点如何协作、有哪些前置约定", "studio-input-save-desc", true, 60.0)),
                )
                .child(
                    view().flex_col().gap(px(5.0))
                        .child(field_label("标签 tags（逗号分隔，便于检索）"))
                        .child(k::text_field(s.save_as_tags, "例如：iOS, 独立验收, 并行审查", "studio-input-save-tags", false, 34.0)),
                )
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
                            let sig = s.save_as_publish; move || { let n = !sig.get(); sig.set(n); }
                        },
                    )
                    .self_start(),
                )
                .child(k::text_label("内置模板为只读基准：在内置模板上修改后保存，会自动另存为你的专属模板，绝不污染内置默认配置。", 11.0, t::text_muted())),
        )
        .child(footer_row(vec![
            k::btn_small("取消", k::BtnKind::Secondary, "studio-save-as-cancel", {
                let sig = s.save_as_open; move || sig.set(false)
            }).into_element(),
            dyn_btn(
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

fn publish_modal(st: Store) -> AnyElement {
    k::modal_card(st.wf_studio.publish_open, "modal-studio-publish", 580.0, 720.0, {
        let cb = st.clone();
        move || publish_body(cb.clone()).into_element()
    })
}

fn publish_body(st: Store) -> View {
    let s = st.wf_studio.clone();
    view()
        .flex_col()
        .child(k::modal_header("发布模板新版本", "生成不可变版本快照（每模板保留最近 50 版）；已运行任务不会被改动", {
            let sig = s.publish_open; move || sig.set(false)
        }, "studio-publish-close"))
        .child(
            view()
                .flex_col()
                .gap(px(12.0))
                .p(px(20.0))
                .child(
                    text({
                        let s = s.clone();
                        move || k::sh(format!("即将发布版本：v{}（当前已发布 headVersion = v{}）", s.current_tpl_head_version.get() + 1, s.current_tpl_head_version.get()))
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
                        .child(field_label("相对上一发布版本的差异"))
                        .child(each(
                            {
                                let s = s.clone();
                                move || {
                                    let pub_n = s.published_spec.get().map(|v| crate::state::workflow_studio::spec_nodes_from_value(&Some(v))).unwrap_or_default();
                                    m::compute_local_diff(&pub_n, &s.nodes.get()).detail_lines()
                                }
                            },
                            |l: &String| l.clone(),
                            |item: ReadSignal<String>, _| -> AnyElement {
                                text(move || k::sh(item.get())).text_size(px(11.2)).text_color(t::text_sec()).into_element()
                            },
                        )),
                )
                .child(
                    view().flex_col().gap(px(5.0))
                        .child(field_label("版本备注 note（记录本次改了什么、为什么改）"))
                        .child(k::text_field(s.publish_note, "例如：增加安全扫描并行分支，调整验收自动重试为 2 次", "studio-input-publish-note", true, 64.0)),
                ),
        )
        .child(footer_row(vec![
            k::btn_small("取消", k::BtnKind::Secondary, "studio-publish-cancel", {
                let sig = s.publish_open; move || sig.set(false)
            }).into_element(),
            k::btn_small("确认发布版本", k::BtnKind::Primary, "studio-confirm-publish", {
                let c = st.clone(); move || c.studio_confirm_publish()
            }).into_element(),
        ]))
}

fn launch_modal(st: Store) -> AnyElement {
    k::modal_card(st.wf_studio.launch_open, "modal-studio-launch", 660.0, 850.0, {
        let cb = st.clone();
        move || launch_body(cb.clone()).into_element()
    })
}

fn launch_body(st: Store) -> View {
    let s = st.wf_studio.clone();
    view()
        .flex_col()
        .child(k::modal_header("以此图新建工作流任务", "把当前画布的 DAG 作为初始工作流创建新任务；agent goal 中的 {{goal}} 自动替换为下方总目标", {
            let sig = s.launch_open; move || sig.set(false)
        }, "studio-launch-close"))
        .child(
            view()
                .flex_col()
                .gap(px(11.0))
                .p(px(20.0))
                .child(
                    view().flex_col().gap(px(5.0))
                        .child(field_label("任务总目标 Goal *（注入 {{goal}}，也是子节点共享的整体上下文）"))
                        .child(k::text_field(s.launch_goal, "例如：为订单详情页新增优惠券叠加计算并通过 iOS 模拟器验收", "studio-launch-goal", true, 74.0)),
                )
                .child(
                    view().flex_row().gap(px(12.0))
                        .child(view().flex_1().flex_col().gap(px(5.0))
                            .child(field_label("工程目录 CWD"))
                            .child(k::text_field(s.launch_cwd, "/Users/you/Git/project", "studio-launch-cwd", false, 34.0)))
                        .child(view().w(px(170.0)).flex_col().gap(px(5.0))
                            .child(field_label("预算预算上限 USD（可选）"))
                            .child(k::text_field(s.launch_budget, "例如 20", "studio-launch-budget", false, 34.0))),
                )
                .child(
                    view().flex_col().gap(px(5.0))
                        .child(field_label("父任务独立验收命令 verifyCommands（每行一条；未写 command 的节点继承它）"))
                        .child(k::text_field(s.launch_verify, "cargo test\n./verify.sh", "studio-launch-verify", true, 58.0)),
                )
                .child(
                    view().flex_col().gap(px(5.0))
                        .child(field_label("父工作区隔离模式（子节点默认 in-place 共享父集成目录以传递代码成果）"))
                        .child(k::select_pills(
                            &[("in-place", "原地/共享"), ("auto", "自动"), ("worktree", "独立 worktree"), ("pool", "目录池")],
                            s.launch_iso,
                            { let sig = s.launch_iso; move |v| sig.set(v) },
                            "studio-liso-",
                        )),
                )
                .child(
                    view().flex_row().gap(px(14.0)).items_end()
                        .child(view().flex_col().gap(px(5.0))
                            .child(field_label("自治档位"))
                            .child(k::select_pills(
                                &[("A1", "A1"), ("A2", "A2"), ("A3", "A3")],
                                s.launch_auto,
                                { let sig = s.launch_auto; move |v| sig.set(v) },
                                "studio-lauto-",
                            )))
                        .child(view().flex_col().gap(px(5.0))
                            .child(field_label("父级 Harness"))
                            .child(k::select_pills(
                                &[("omp-rpc", "omp"), ("acp:claude", "Claude ACP"), ("acp:codex", "Codex ACP")],
                                s.launch_driver,
                                { let sig = s.launch_driver; move |v| sig.set(v) },
                                "studio-ldrv-",
                            ))),
                )
                .child(
                    k::toggle_btn(
                        { let sig = s.launch_autostart; move || if sig.get() { "创建后立即启动执行（推荐）" } else { "仅创建任务，暂不启动" } },
                        { let sig = s.launch_autostart; move || sig.get() },
                        "studio-launch-autostart",
                        { let sig = s.launch_autostart; move || { let n = !sig.get(); sig.set(n); } },
                    )
                    .self_start(),
                ),
        )
        .child(footer_row(vec![
            k::btn_small("取消", k::BtnKind::Secondary, "studio-launch-cancel", {
                let sig = s.launch_open; move || sig.set(false)
            }).into_element(),
            dyn_btn(
                { let sig = s.launch_autostart; move || if sig.get() { k::sh("创建并启动任务") } else { k::sh("创建任务") } },
                k::BtnKind::Primary,
                "studio-confirm-launch",
                { let c = st.clone(); move || c.studio_confirm_launch() },
            ).into_element(),
        ]))
}

fn apply_confirm_modal(st: Store) -> AnyElement {
    k::modal_card(st.wf_studio.apply_confirm_open, "modal-studio-apply", 640.0, 780.0, {
        let cb = st.clone();
        move || apply_body(cb.clone()).into_element()
    })
}

fn apply_body(st: Store) -> View {
    let s = st.wf_studio.clone();
    view()
        .flex_col()
        .child(k::modal_header("确认应用图变更到实例", "服务端按当前线上图做原子合并（删除自动 bypass、CAS 版本保护、单事务生效）", {
            let sig = s.apply_confirm_open; move || sig.set(false)
        }, "studio-apply-close"))
        .child(
            view()
                .flex_col()
                .gap(px(12.0))
                .p(px(20.0))
                .child(
                    scroll().h(px(260.0)).w_full().child(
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
                            let sig = s.apply_reset_changed_done; move || { let n = !sig.get(); sig.set(n); }
                        }))
                        .child(k::toggle_btn("连带重跑受影响下游已完成节点", {
                            let sig = s.apply_reset_downstream; move || sig.get()
                        }, "studio-apply-reset-downstream", {
                            let sig = s.apply_reset_downstream; move || { let n = !sig.get(); sig.set(n); }
                        })),
                )
                .child(k::text_label("已完成且未勾选重跑的节点会保留成果与摘要（Continue-after-Done）；正在运行的受影响节点仅在你点击确认后才取消并重新调度。", 11.0, t::text_muted())),
        )
        .child(footer_row(vec![
            k::btn_small("取消", k::BtnKind::Secondary, "studio-apply-cancel", {
                let sig = s.apply_confirm_open; move || sig.set(false)
            }).into_element(),
            k::btn_small("确认应用", k::BtnKind::Primary, "studio-confirm-apply", {
                let c = st.clone(); move || c.studio_confirm_apply_modal()
            }).into_element(),
        ]))
}

fn remove_node_modal(st: Store) -> AnyElement {
    k::modal_card(st.wf_studio.remove_node_open, "modal-studio-remove-node", 600.0, 700.0, {
        let cb = st.clone();
        move || remove_body(cb.clone()).into_element()
    })
}

fn remove_body(st: Store) -> View {
    let s = st.wf_studio.clone();
    view()
        .flex_col()
        .child(k::modal_header("确认从画布移除节点", "本地画布移除后不会立即改动线上任务；实例模式需点击「保存/运行」、模板模式需「发布」后生效", {
            let sig = s.remove_node_open; move || sig.set(false)
        }, "studio-remove-close"))
        .child(
            view()
                .p(px(20.0))
                .child(
                    view()
                        .p(px(12.0))
                        .rounded(px(9.0))
                        .bg(t::well())
                        .child(text({
                            let sig = s.remove_node_preview;
                            move || k::sh(sig.get())
                        }).text_size(px(12.0)).line_height(px(18.0)).text_color(t::text()).w_full()),
                ),
        )
        .child(footer_row(vec![
            k::btn_small("取消", k::BtnKind::Secondary, "studio-remove-cancel", {
                let sig = s.remove_node_open; move || sig.set(false)
            }).into_element(),
            k::btn_small("确认从画布移除", k::BtnKind::Danger, "studio-confirm-remove-node", {
                let c = st.clone(); move || c.studio_confirm_remove_node()
            }).into_element(),
        ]))
}

fn discard_modal(st: Store) -> AnyElement {
    k::modal_card(st.wf_studio.discard_confirm_open, "modal-studio-discard", 560.0, 520.0, {
        let cb = st.clone();
        move || discard_body(cb.clone()).into_element()
    })
}

fn discard_body(st: Store) -> View {
    let s = st.wf_studio.clone();
    view()
        .flex_col()
        .child(k::modal_header("存在未保存的画布更改", "切换模板、实例或新建前，请选择如何处理当前画布上的修改", {
            let sig = s.discard_confirm_open; move || sig.set(false)
        }, "studio-discard-close"))
        .child(
            view()
                .p(px(20.0))
                .child(k::text_label("保存草稿会把当前画布写入模板草稿箱（不改动已发布版本，也不影响运行中的任务）；若希望直接丢弃本地更改请选择「放弃更改」。", 12.0, t::text_sec())),
        )
        .child(footer_row(vec![
            k::btn_small("取消", k::BtnKind::Ghost, "studio-discard-cancel", {
                let s = s.clone(); move || { s.discard_confirm_open.set(false); s.pending_action.set(String::new()); }
            }).into_element(),
            k::btn_small("放弃更改", k::BtnKind::Secondary, "studio-discard-confirm", {
                let c = st.clone(); move || c.run_studio_confirmed_pending_action(false)
            }).into_element(),
            k::btn_small("保存草稿并继续", k::BtnKind::Primary, "studio-discard-save-continue", {
                let c = st.clone(); move || c.run_studio_confirmed_pending_action(true)
            }).into_element(),
        ]))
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
                } else { t.name.clone() };
                let sig_choice = cb.launch_tpl_choice;
                view()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(7.0))
                    .border(px(1.0))
                    .cursor_pointer()
                    .test_id(&format!("studio-composer-tpl-{}", tid))
                    .bg(move || if sig_choice.get() == tid_cmp { t::accent().opacity(0.2) } else { t::card() })
                    .border_color(move || if sig_choice.get() == t.id { t::accent() } else { t::border() })
                    .on_press({
                        let tc = sig_choice;
                        move || tc.set(tid.clone())
                    })
                    .child(text(name).text_size(px(10.8)).text_color(t::text_sec()).number_of_lines(1))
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
            view().flex_row().items_center().justify_between()
                .child(field_label("工作流蓝图（选择模板或在编排工坊自定义 DAG）"))
                .child(k::btn_small("在编排工坊设计 DAG →", k::BtnKind::Secondary, "btn-composer-open-studio-design", {
                    let c = st.clone(); move || {
                        c.composer_open.set(false);
                        c.studio_open_template_mode();
                        let chosen = c.launch_tpl_choice.get();
                        if !chosen.is_empty() {
                            c.studio_request_open_template(&chosen);
                        } else if c.wf_studio.nodes.get().is_empty() {
                            c.studio_new_template_now();
                        }
                        c.set_notice("在编排画布设计完成后，点击右上角「以此图新建任务」即可按自定义 DAG 启动", "info");
                    }
                })),
        )
        .child(
            view().flex_row().flex_wrap().gap(px(5.0)).items_center()
                .child(k::toggle_btn("标准双阶段默认", {
                    let sig = st.launch_tpl_choice; move || sig.get().is_empty()
                }, "studio-composer-tpl-default", {
                    let sig = st.launch_tpl_choice; move || sig.set(String::new())
                }))
                .child(chips),
        )
}
