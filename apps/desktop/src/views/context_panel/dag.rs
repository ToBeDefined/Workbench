use crate::state::{Store, node_status_zh};
use crate::types::{NodeViewDto, status_tone};
use crate::ui_kit as k;
use crate::ui_kit::card;
use crate::ui_kit::{Metric, Paint};
use nsh_core::prelude::*;

pub(super) fn dag_view(st: Store) -> View {
    let st_ver = st.clone();
    let st_add_cond = st.clone();
    let st_add_press = st.clone();
    let st_ref_press = st.clone();
    let st_hint_cond = st.clone();
    let st_err_cond = st.clone();
    let st_err_txt = st.clone();
    let st_mp_cond = st.clone();
    let st_mp_sel = st.clone();
    let st_mp_cb = st.clone();
    let st_empty_cond = st.clone();
    let st_empty_body = st.clone();
    let st_items = st.clone();
    let st_cards = st.clone();

    card().flex_1().h_full().child(
        scroll().w_full().h_full().child(
            view()
                .flex_col()
                .gap(k::Space::Lg.to_points())
                .p(k::Space::Xl.to_points())
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::heading("工作流 DAG · 动态编排", 13.5))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(k::Space::Md.to_points())
                                .child(
                                    text(move || {
                                        let v = st_ver.wf_graph_version().get();
                                        if v > 0 { k::sh(format!("图 v{}", v)) } else { k::sh("只读视图") }
                                    })
                                    .text_size(Metric::TypeSmall.points())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(Paint::ActionSurface.color()),
                                )
                                .child(when(
                                    {
                                        let sc = st.clone();
                                        move || sc.wf_graph_supported().get() || sc.ledger().get().mode == "workflow"
                                    },
                                    {
                                        let cb = st.clone();
                                        move || view().flex_row().items_center().gap(k::Space::Sm.to_points())
                                            .child(k::btn_small("打开编排画布", k::BtnKind::Primary, "btn-dag-open-studio", {
                                                let a = cb.clone(); move || a.studio_open_instance_current()
                                            }))
                                            .child(k::btn_small("存为模板", k::BtnKind::Secondary, "btn-dag-save-as-tpl", {
                                                let a = cb.clone(); move || a.studio_save_instance_as_template()
                                            }))
                                            .into_element()
                                    },
                                ))
                                .child(when(
                                    move || st_add_cond.wf_graph_supported().get(),
                                    move || {
                                        let st_ap = st_add_press.clone();
                                        k::btn_small("+ 添加节点", k::BtnKind::Secondary, "btn-wf-add-node", move || {
                                            st_ap.open_wf_add_node("tail");
                                        })
                                        .into_element()
                                    },
                                ))
                                .child(k::btn_small("刷新", k::BtnKind::Secondary, "btn-wf-refresh", move || {
                                    st_ref_press.refresh_workflow_graph();
                                })),
                        ),
                )
                .child(when(
                    move || st_hint_cond.wf_graph_supported().get(),
                    || {
                        k::text_label(
                            "支持可视化画布拖拽编排、连线与自动防环、节点级自动重试与失败策略、模板保存与版本回滚；点击「打开编排画布」进入完整编辑面板。",
                            11.5,
                            Paint::Hint.color(),
                        )
                        .into_element()
                    },
                ))
                .child(when(
                    move || !st_err_cond.wf_graph_error().get().is_empty(),
                    move || {
                        view()
                            .w_full()
                            .p(Metric::InsetField.points())
                            .rounded(Metric::CornerInput.points())
                            .bg(Paint::Warning.color().opacity(0.12))
                            .border(Metric::StrokeOutline.points())
                            .border_color(Paint::Warning.color().opacity(0.4))
                            .child(k::text_label(st_err_txt.wf_graph_error().get(), 11.5, Paint::Secondary.color()))
                            .into_element()
                    },
                ))
                .child(when(
                    move || st_mp_cond.wf_graph_supported().get(),
                    move || {
                        let st_mpcb = st_mp_cb.clone();
                        view()
                            .flex_row()
                            .items_center()
                            .gap(Metric::InsetField.points())
                            .child(k::text_label("并发上限", 11.5, Paint::Secondary.color()))
                            .child(k::select_pills(
                                &[
                                    ("1", "1 路"),
                                    ("2", "2 路"),
                                    ("3", "3 路"),
                                    ("4", "4 路"),
                                    ("6", "6 路"),
                                    ("8", "8 路"),
                                ],
                                st_mp_sel.wf_max_parallel(),
                                move |v| st_mpcb.set_wf_max_parallel(&v),
                                "wf-mp-",
                            ))
                            .into_element()
                    },
                ))
                .child(when(
                    move || {
                        let l = st_empty_cond.ledger().get();
                        l.mode != "workflow" && l.workflow_nodes.is_empty()
                    },
                    move || {
                        let st_b = st_empty_body.clone();
                        view()
                            .flex_col()
                            .gap(Metric::InsetField.points())
                            .p(k::Space::Xxxl.to_points())
                            .rounded(Metric::CornerCard.points())
                            .bg(Paint::AlternatePanel.color())
                            .border(Metric::StrokeOutline.points())
                            .border_color(Paint::Outline.color())
                            .items_center()
                            .child(k::text_label("当前任务尚未采用工作流 DAG 编排", 13.0, Paint::Body.color()))
                            .child(k::text_label("新建任务时选择「工作流」模式（或使用自定义 workflowSpec），即可在此动态增删节点、重跑失败分支并共享集成工作区成果。", 11.5, Paint::Hint.color()))
                            .child(
                                k::btn_small("以工作流模式新建任务", k::BtnKind::Primary, "btn-wf-new-workflow", move || {
                                    st_b.studio_open_workflow_composer();
                                })
                                .self_start(),
                            )
                            .into_element()
                    },
                ))
                .child(each(
                    move || st_items.wf_active_nodes(),
                    |n: &NodeViewDto| format!("{}|{}|{}|{}", n.node_id, n.status, n.attempt, n.depends_on.join(",")),
                    move |item: ReadSignal<NodeViewDto>, _| -> AnyElement {
                        dag_node_card(st_cards.clone(), item.get()).into_element()
                    },
                )),
        ),
    )
}

fn dag_node_card(st: Store, n: NodeViewDto) -> View {
    let kind_lbl = if n.kind_label.is_empty() {
        n.kind.clone()
    } else {
        n.kind_label.clone()
    };
    let title = if n.title.is_empty() {
        n.node_id.clone()
    } else {
        n.title.clone()
    };
    let summary = n.summary.clone();
    let has_summary = !summary.is_empty();
    let child_tid = n.child_task_id.clone().unwrap_or_default();
    let has_child = !child_tid.is_empty();
    let status = n.status.clone();
    let node_id = n.node_id.clone();
    let deps = n.depends_on.clone();
    let cmd = n.command.clone().unwrap_or_default();
    let goal = n.goal.clone().unwrap_or_default();
    let has_cmd = !cmd.trim().is_empty();
    let has_goal = !has_cmd && !goal.trim().is_empty();
    let actions = workstation_desktop_core::derive_dag_node_actions(
        &status,
        st.wf_graph_supported().get(),
        has_child,
    );

    let mut dep_block = view().flex_col().gap(k::Space::Xs.to_points());
    if deps.is_empty() {
        dep_block = dep_block.child(k::text_label(
            "并行起点（无前置依赖）",
            10.8,
            Paint::Hint.color(),
        ));
    } else {
        let mut idx = 0;
        while idx < deps.len().min(24) {
            let row_kids: Vec<AnyElement> = deps
                .iter()
                .skip(idx)
                .take(8)
                .map(|d| k::pill(d.clone(), "accent").into_element())
                .collect();
            idx += 8;
            dep_block = dep_block.child(
                view()
                    .flex_row()
                    .gap(k::Space::Xs.to_points())
                    .items_center()
                    .children(row_kids),
            );
        }
    }

    let mut btns: Vec<AnyElement> = Vec::new();
    if has_child {
        let st_j = st.clone();
        let tid = child_tid.clone();
        let lbl = if status == "running" {
            "打开子任务 →".to_string()
        } else {
            format!("打开子任务 {} →", crate::timeline::truncate_chars(&tid, 14))
        };
        btns.push(
            k::btn_small(
                lbl,
                k::BtnKind::Secondary,
                &format!("wf-open-child-{}", node_id),
                move || st_j.select_task(&tid),
            )
            .into_element(),
        );
        if actions.can_steer_child {
            let st_s = st.clone();
            let tid_s = child_tid.clone();
            btns.push(
                k::btn_small(
                    "插话纠偏",
                    k::BtnKind::Secondary,
                    &format!("wf-steer-{}", node_id),
                    move || {
                        st_s.select_task(&tid_s);
                        st_s.set_notice(
                            "已进入节点子任务会话，可直接在底部输入框输入插话并发送",
                            "info",
                        );
                    },
                )
                .into_element(),
            );
        }
    }
    if actions.can_edit {
        let st_e = st.clone();
        let nid = node_id.clone();
        btns.push(
            k::btn_small(
                "编辑",
                k::BtnKind::Secondary,
                &format!("wf-edit-{}", node_id),
                move || st_e.open_wf_edit_node(&nid),
            )
            .into_element(),
        );
    }
    if actions.can_retry {
        let st_r = st.clone();
        let nid = node_id.clone();
        btns.push(
            k::btn_small(
                "重跑",
                k::BtnKind::Primary,
                &format!("wf-retry-{}", node_id),
                move || st_r.retry_wf_node(&nid, false),
            )
            .into_element(),
        );
    }
    if actions.can_remove {
        let st_rm = st.clone();
        let nid = node_id.clone();
        btns.push(
            k::btn_small(
                "移除",
                k::BtnKind::Ghost,
                &format!("wf-remove-{}", node_id),
                move || st_rm.request_wf_remove(&nid),
            )
            .into_element(),
        );
    }

    let mut card_v = view()
        .p(Metric::InsetCard.points())
        .rounded(Metric::InsetPanel.points())
        .border(Metric::StrokeOutline.points())
        .border_color(Paint::Outline.color())
        .bg(Paint::AlternatePanel.color())
        .flex_col()
        .gap(Metric::InsetRowPlus.points())
        .test_id(&format!("wf-card-{}", node_id))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(k::Space::Md.to_points())
                        .child(k::pill(kind_lbl, "accent"))
                        .child(k::text_label(title, 12.5, Paint::Body.color()))
                        .child(k::text_label(
                            format!("尝试 {}", n.attempt),
                            10.5,
                            Paint::Hint.color(),
                        )),
                )
                .child(k::pill(node_status_zh(&status), status_tone(&status))),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(k::Space::Md.to_points())
                .child(k::text_label("依赖", 10.8, Paint::Hint.color()))
                .child(dep_block),
        );

    if has_cmd {
        card_v = card_v.child(
            view()
                .w_full()
                .px(Metric::InsetField.points())
                .py(k::Space::Sm.to_points())
                .rounded(Metric::CornerButton.points())
                .bg(Paint::Recessed.color())
                .child(k::mono_label(
                    format!("$ {}", cmd),
                    11.0,
                    Paint::Code.color(),
                )),
        );
    } else if has_goal {
        card_v = card_v.child(k::text_label(
            crate::timeline::truncate_chars(goal.trim(), 120),
            11.2,
            Paint::Hint.color(),
        ));
    }
    if has_summary {
        card_v = card_v.child(k::text_label(summary, 11.5, Paint::Secondary.color()));
    }
    if !btns.is_empty() {
        card_v = card_v.child(
            view()
                .flex_row()
                .items_center()
                .gap(k::Space::Sm.to_points())
                .children(btns),
        );
    }
    card_v
}
