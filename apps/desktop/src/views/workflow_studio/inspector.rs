use super::diagnostics::{check_view, history_view};
use super::format_min_sec;
use crate::state::Store;
use crate::theme as t;
use crate::ui_copy;
use crate::ui_kit as k;
use nsh_core::AccessibilityState;
use nsh_core::prelude::*;

pub(super) fn right_inspector(st: Store, window_id: &str) -> View {
    let tabs = k::select_pills(
        &[("props", "属性"), ("check", "预检"), ("history", "历史")],
        st.wf_studio.right_tab,
        {
            let c = st.clone();
            move |val| c.studio_select_right_tab(&val.to_string())
        },
        "studio-right-tab-",
    );

    view()
        .w(px(296.0))
        .min_w(px(296.0))
        .h_full()
        .flex_col()
        .bg(t::bg_side())
        .border_l(px(1.0))
        .border_color(t::hairline())
        .child(view().p(px(10.0)).pb(px(8.0)).child(tabs))
        .child(
            view()
                .flex_1()
                .w_full()
                .overflow_hidden()
                .child(when(
                    {
                        let sig = st.wf_studio.right_tab;
                        move || sig.get() == "props"
                    },
                    {
                        let cb = st.clone();
                        {
                            let w = window_id.to_string();
                            move || {
                                scroll()
                                    .w_full()
                                    .h_full()
                                    .child(props_router(cb.clone(), &w))
                                    .into_element()
                            }
                        }
                    },
                ))
                .child(when(
                    {
                        let sig = st.wf_studio.right_tab;
                        move || sig.get() == "check"
                    },
                    {
                        let cb = st.clone();
                        move || {
                            scroll()
                                .w_full()
                                .h_full()
                                .child(check_view(cb.clone()))
                                .into_element()
                        }
                    },
                ))
                .child(when(
                    {
                        let sig = st.wf_studio.right_tab;
                        move || sig.get() == "history"
                    },
                    {
                        let cb = st.clone();
                        move || {
                            scroll()
                                .w_full()
                                .h_full()
                                .child(history_view(cb.clone()))
                                .into_element()
                        }
                    },
                )),
        )
}

fn props_router(st: Store, window_id: &str) -> View {
    let win_node = window_id.to_string();
    let win_global = window_id.to_string();
    let sel_edge = st.wf_studio.selected_edge;
    let sel_node = st.wf_studio.selected_node;
    view()
        .w_full()
        .flex_col()
        .child(when(move || sel_edge.get().is_some(), {
            let cb = st.clone();
            move || edge_props_view(cb.clone()).into_element()
        }))
        .child(when(
            {
                let es = sel_edge;
                move || es.get().is_none() && !sel_node.get().is_empty()
            },
            {
                let cb = st.clone();
                move || node_props_view(cb.clone(), &win_node).into_element()
            },
        ))
        .child(when(
            {
                let es = sel_edge;
                move || es.get().is_none() && sel_node.get().is_empty()
            },
            {
                let cb = st.clone();
                move || global_props_view(cb.clone(), &win_global).into_element()
            },
        ))
}

pub(super) fn card_section() -> View {
    k::flat_card().flex_col().gap(px(8.0)).p(px(11.0)).w_full()
}

fn global_props_view(st: Store, window_id: &str) -> View {
    let s = st.wf_studio.clone();
    let stats_card = card_section()
        .child(k::field_label("拓扑统计（实时本地计算）"))
        .child(k::kv_row("节点 / 连线", {
            let s = s.clone();
            move || {
                k::sh(format!(
                    "{} / {}",
                    s.validation.get().stats.node_count,
                    s.validation.get().stats.edge_count
                ))
            }
        }))
        .child(k::kv_row("层数 / 关键路径", {
            let s = s.clone();
            move || {
                k::sh(format!(
                    "{} / {}",
                    s.validation.get().stats.layer_count,
                    s.validation.get().stats.critical_path_length
                ))
            }
        }))
        .child(k::kv_row("链路超时上限合计", {
            let s = s.clone();
            move || {
                k::sh(format_min_sec(
                    s.validation.get().stats.estimated_timeout_sec,
                ))
            }
        }));

    view()
        .flex_col()
        .gap(px(10.0))
        .p(px(12.0))
        .w_full()
        .child(k::heading(
            if st.wf_studio.mode.get() == "template" {
                "模板全局设置"
            } else {
                "实例编排设置"
            },
            t::typography::SIZE_MD,
        ))
        .child(k::labeled_text_field_on_change(
            ui_copy::STUDIO_FIELD_GRAPH_NAME,
            s.graph_name,
            "工作流名称",
            "studio-ins-graph-name",
            false,
            33.0,
            {
                let c = st.clone();
                move |v| c.studio_set_graph_name(v)
            },
        ))
        .child(
            view().flex_col().gap(px(5.0))
                .child(k::field_label(ui_copy::STUDIO_FIELD_MAX_PARALLEL))
                .child(k::select_pills(
                    &[("1", "1 路"), ("2", "2 路"), ("3", "3 路"), ("4", "4 路"), ("6", "6 路"), ("8", "8 路")],
                    s.max_parallel,
                    {
                        let c = st.clone(); move |v| c.studio_set_max_parallel(&v)
                    },
                    "studio-mp-",
                )),
        )
        .child(stats_card)
        .child(edge_picker_card(st.clone()))
        .child(when(
            {
                let s = s.clone();
                move || s.mode.get() == "instance" && !s.instance_source_tpl_id.get().is_empty()
            },
            {
                let cb = st.clone();
                move || {
                    card_section()
                        .child(k::field_label("模板血缘（派生来源）"))
                        .child(text({
                            let s = cb.wf_studio.clone();
                            move || k::sh(s.instance_source_tpl_id.get())
                        }).text_size(px(10.8)).font_family("SF Mono, Menlo, monospace").text_color(t::accent_soft()))
                        .child(k::text_label(text_val_source_ver(&cb.wf_studio), 10.8, t::text_muted()))
                        .child(k::btn_small("在模板工坊打开源模板", k::BtnKind::Secondary, "studio-view-source-tpl-btn", {
                            let a = cb.clone(); move || {
                                let id = a.wf_studio.instance_source_tpl_id.get();
                                if !id.is_empty() { a.studio_request_open_template(&id); }
                            }
                        }))
                        .into_element()
                }
            },
        ))
        .child(
            card_section()
                .child(k::field_label("画布可用模板变量（运行时自动替换）"))
                .child(k::mono_label("{{goal}} / {{task.goal}} → 父任务总目标", 10.5, t::text_sec()))
                .child(k::mono_label("{{task.cwd}} → 父工作区集成目录", 10.5, t::text_sec()))
                .child(k::mono_label("{{node.id}} / {{node.title}} → 节点信息", 10.5, t::text_sec())),
        )
        .child(
            card_section()
                .child(k::field_label("操作提示"))
                .child(k::text_label("点击画布节点编辑其属性；点击右侧圆点进入连线模式后点目标节点即可连线（自动防环）。", 10.8, t::text_muted()))
                .child(
                    view().flex_row().gap(px(6.0))
                        .child(k::btn_small("另存/编辑模板信息", k::BtnKind::Secondary, "studio-global-save-as", {
                            let c = st.clone(); let w = window_id.to_string(); move || { c.studio_set_window_hint(&w); c.studio_open_save_as_modal() }
                        }))
                        .into_element(),
                ),
        )
}

fn text_val_source_ver(s: &crate::state::workflow_studio::WorkflowStudioState) -> String {
    let v = s.instance_source_tpl_ver.get();
    if v > 0 {
        format!("源模板发布版本 v{}", v)
    } else {
        "未记录源模板版本".into()
    }
}

fn edge_props_view(st: Store) -> View {
    view()
        .flex_col()
        .gap(px(10.0))
        .p(px(12.0))
        .w_full()
        .child(k::heading("连线依赖详情", t::typography::SIZE_MD))
        .child(
            card_section()
                .child(k::mono_label(text_edge_str(&st), 12.0, t::accent_soft()))
                .child(k::text_label("箭头起点（源节点）完成或跳过后，目标节点才进入待调度集合。删除此连线仅解除前置依赖关系，不删除节点。", 11.0, t::text_muted())),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    k::icon_button(
                        None,
                        "← 上一条",
                        "选择上一条连线",
                        k::BtnKind::Secondary,
                        "studio-edge-props-prev",
                        {
                            let c = st.clone();
                            move || c.studio_cycle_edge(-1)
                        },
                    )
                    .px(px(8.0))
                    .py(px(4.0)),
                )
                .child(
                    k::icon_button(
                        None,
                        "下一条 →",
                        "选择下一条连线",
                        k::BtnKind::Secondary,
                        "studio-edge-props-next",
                        {
                            let c = st.clone();
                            move || c.studio_cycle_edge(1)
                        },
                    )
                    .px(px(8.0))
                    .py(px(4.0)),
                ),
        )
        .child(
            k::btn_small("删除此连线", k::BtnKind::Danger, "inspector-delete-edge", {
                let c = st.clone(); move || c.studio_delete_selected_edge()
            })
            .self_start(),
        )
        .child(k::btn_small("取消选中", k::BtnKind::Ghost, "studio-deselect-edge", { let c = st.clone(); move || c.studio_clear_selected_edge_ui() }).self_start())
}

#[derive(Debug, Clone, PartialEq)]
struct EdgePickerItem {
    key: String,
    from: String,
    to: String,
    label: String,
    selected: bool,
}

fn edge_picker_card(st: Store) -> View {
    let edges_src = {
        let c = st.clone();
        move || {
            let sel = c.wf_studio.selected_edge.get();
            c.studio_all_edges()
                .into_iter()
                .map(|(from, to)| {
                    let selected = sel.as_ref() == Some(&(from.clone(), to.clone()));
                    let label = format!("{} → {}", from, to);
                    let key = format!("{}->{}", from, to);
                    EdgePickerItem {
                        key,
                        from,
                        to,
                        label,
                        selected,
                    }
                })
                .collect::<Vec<EdgePickerItem>>()
        }
    };

    card_section()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(k::field_label("连线选择（单击定位）"))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            k::icon_button(
                                None,
                                "‹",
                                "上一条连线",
                                k::BtnKind::Secondary,
                                "studio-inspector-edge-prev",
                                {
                                    let c = st.clone();
                                    move || c.studio_cycle_edge(-1)
                                },
                            )
                            .px(px(6.0))
                            .py(px(2.5)),
                        )
                        .child(
                            k::icon_button(
                                None,
                                "›",
                                "下一条连线",
                                k::BtnKind::Secondary,
                                "studio-inspector-edge-next",
                                {
                                    let c = st.clone();
                                    move || c.studio_cycle_edge(1)
                                },
                            )
                            .px(px(6.0))
                            .py(px(2.5)),
                        ),
                ),
        )
        .child(when(
            {
                let c = st.clone();
                move || c.studio_all_edges().is_empty()
            },
            || k::text_label("当前画布暂无连线。", 10.8, t::text_muted()).into_element(),
        ))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .role(AccessibilityRole::Group)
                .label(k::sh("工作流连线列表"))
                .child(each(edges_src, |item: &EdgePickerItem| item.key.clone(), {
                    let st_e = st.clone();
                    move |item: ReadSignal<EdgePickerItem>, _| -> AnyElement {
                        let it = item.get();
                        let from = it.from.clone();
                        let to = it.to.clone();
                        let tid = format!("studio-edge-item-{}-{}", from, to);
                        let c = st_e.clone();
                        k::interactive_row(&tid, move || c.studio_select_edge(&from, &to))
                            .w_full()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(move || {
                                if item.get().selected {
                                    t::seg_active()
                                } else {
                                    t::well()
                                }
                            })
                            .border(px(1.0))
                            .border_color(move || {
                                if item.get().selected {
                                    t::accent_soft()
                                } else {
                                    t::hairline()
                                }
                            })
                            .selected(move || item.get().selected)
                            .accessibility_label(move || {
                                Some(k::sh(format!("选择连线 {}", item.get().label)))
                            })
                            .child(
                                text(move || k::sh(item.get().label.clone()))
                                    .text_size(px(11.0))
                                    .font_family("SF Mono, Menlo, monospace")
                                    .text_color(t::text_sec())
                                    .truncate()
                                    .whitespace_nowrap()
                                    .number_of_lines(1),
                            )
                            .into_element()
                    }
                })),
        )
}

fn text_edge_str(st: &Store) -> String {
    st.wf_studio
        .selected_edge
        .get()
        .map(|(f, t)| format!("{}  →  {}", f, t))
        .unwrap_or_default()
}

fn node_props_view(st: Store, window_id: &str) -> View {
    let win_np = window_id.to_string();
    let s = st.wf_studio.clone();
    view()
        .flex_col()
        .gap(px(10.0))
        .p(px(12.0))
        .w_full()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(k::heading("节点属性", t::typography::SIZE_MD))
                .child(k::btn_small(
                    "取消选中",
                    k::BtnKind::Ghost,
                    "studio-deselect-node",
                    {
                        let c = st.clone();
                        move || c.studio_clear_selected_node_ui()
                    },
                )),
        )
        .child(k::labeled_text_field_on_change(
            ui_copy::STUDIO_FIELD_NODE_TITLE,
            s.sel_title,
            "输入清晰可读的节点名称",
            "studio-ins-title",
            false,
            33.0,
            {
                let c = st.clone();
                move |v| c.studio_set_sel_title(v)
            },
        ))
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(k::field_label(ui_copy::STUDIO_FIELD_NODE_KIND))
                .child(k::select_pills(
                    &[
                        ("agent", "智能体"),
                        ("command", "命令"),
                        ("mobile", "移动端"),
                        ("gate", "门禁"),
                    ],
                    s.sel_kind,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_kind(&v)
                    },
                    "studio-kind-",
                )),
        )
        .child(when(
            {
                let sig = s.sel_kind;
                move || sig.get() == "agent"
            },
            {
                let cb = st.clone();
                move || agent_fields(cb.clone()).into_element()
            },
        ))
        .child(when(
            {
                let sig = s.sel_kind;
                move || sig.get() == "command"
            },
            {
                let cb = st.clone();
                move || command_fields(cb.clone()).into_element()
            },
        ))
        .child(when(
            {
                let sig = s.sel_kind;
                move || sig.get() == "mobile"
            },
            {
                let cb = st.clone();
                move || mobile_fields(cb.clone()).into_element()
            },
        ))
        .child(when(
            {
                let sig = s.sel_kind;
                move || sig.get() == "gate"
            },
            {
                let cb = st.clone();
                move || gate_fields(cb.clone()).into_element()
            },
        ))
        .child(when(
            {
                let sig = s.sel_kind;
                move || sig.get() != "gate"
            },
            {
                let cb = st.clone();
                move || policy_fields(cb.clone()).into_element()
            },
        ))
        .child(deps_fields(st.clone()))
        .child(
            card_section()
                .child(k::labeled_text_field_on_change(
                    ui_copy::STUDIO_FIELD_NODE_CWD,
                    s.sel_cwd,
                    "例如 apps/ios 或 /abs/path",
                    "studio-ins-cwd",
                    false,
                    32.0,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_cwd(v)
                    },
                ))
                .child(
                    view()
                        .flex_col()
                        .gap(px(4.0))
                        .child(k::labeled_text_field_on_change(
                            ui_copy::STUDIO_FIELD_NODE_TIMEOUT,
                            s.sel_timeout,
                            "900",
                            "studio-ins-timeout",
                            false,
                            32.0,
                            {
                                let c = st.clone();
                                move |v| c.studio_set_sel_timeout(v)
                            },
                        ))
                        .child(when(
                            {
                                let sig = s.sel_timeout;
                                move || Store::timeout_input_invalid(&sig.get())
                            },
                            || {
                                k::text_label(
                                    "超时需为 10..=14400 之间的数字（当前输入尚未生效）",
                                    10.5,
                                    t::bad(),
                                )
                                .into_element()
                            },
                        )),
                )
                .child(k::labeled_text_field_on_change(
                    ui_copy::STUDIO_FIELD_PROTECTED_PATHS,
                    s.sel_protected,
                    "verify.sh\nscripts/ci.py",
                    "studio-ins-protected",
                    true,
                    52.0,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_protected(v)
                    },
                )),
        )
        .child(when(
            {
                let s = s.clone();
                move || {
                    if s.mode.get() != "instance" {
                        return false;
                    }
                    let id = s.selected_node.get();
                    s.runtime_map.get().contains_key(&id)
                }
            },
            {
                let cb = st.clone();
                let w = win_np.clone();
                move || runtime_node_card(cb.clone(), &w).into_element()
            },
        ))
        .child(advanced_node_id_card(st.clone()))
        .child(
            view()
                .flex_row()
                .gap(px(6.0))
                .child(k::btn_small(
                    "从此连线 →",
                    k::BtnKind::Secondary,
                    "studio-node-connect-btn",
                    {
                        let c = st.clone();
                        move || {
                            let id = c.wf_studio.selected_node.get();
                            if !id.is_empty() {
                                c.studio_port_out_press(&id);
                            }
                        }
                    },
                ))
                .child(k::btn_small(
                    "删除节点",
                    k::BtnKind::Danger,
                    "studio-delete-selected-node",
                    {
                        let c = st.clone();
                        let w = win_np.clone();
                        move || {
                            let id = c.wf_studio.selected_node.get();
                            if !id.is_empty() {
                                c.studio_set_window_hint(&w);
                                c.studio_request_remove_node(&id);
                            }
                        }
                    },
                )),
        )
        .child(node_position_card(st.clone()))
}

fn node_position_card(st: Store) -> View {
    let s = st.wf_studio.clone();
    let step = crate::studio_model::GRID_SNAP;
    card_section()
        .child(k::field_label("画布坐标与微调（单点 / 键盘）"))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(view().flex_1().child(k::labeled_text_field_on_change(
                    "X 坐标",
                    s.sel_pos_x,
                    "48",
                    "studio-ins-pos-x",
                    false,
                    30.0,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_pos_x_input(v)
                    },
                )))
                .child(view().flex_1().child(k::labeled_text_field_on_change(
                    "Y 坐标",
                    s.sel_pos_y,
                    "48",
                    "studio-ins-pos-y",
                    false,
                    30.0,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_pos_y_input(v)
                    },
                ))),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .role(AccessibilityRole::Group)
                .label(k::sh("节点位置微调按钮"))
                .child(
                    k::icon_button(
                        None,
                        "←",
                        "向左微调节点",
                        k::BtnKind::Secondary,
                        "btn-studio-nudge-left",
                        {
                            let c = st.clone();
                            move || c.studio_nudge_selected_node(-step, 0.0, true)
                        },
                    )
                    .flex_1()
                    .px(px(6.0))
                    .py(px(4.0)),
                )
                .child(
                    k::icon_button(
                        None,
                        "↑",
                        "向上微调节点",
                        k::BtnKind::Secondary,
                        "btn-studio-nudge-up",
                        {
                            let c = st.clone();
                            move || c.studio_nudge_selected_node(0.0, -step, true)
                        },
                    )
                    .flex_1()
                    .px(px(6.0))
                    .py(px(4.0)),
                )
                .child(
                    k::icon_button(
                        None,
                        "↓",
                        "向下微调节点",
                        k::BtnKind::Secondary,
                        "btn-studio-nudge-down",
                        {
                            let c = st.clone();
                            move || c.studio_nudge_selected_node(0.0, step, true)
                        },
                    )
                    .flex_1()
                    .px(px(6.0))
                    .py(px(4.0)),
                )
                .child(
                    k::icon_button(
                        None,
                        "→",
                        "向右微调节点",
                        k::BtnKind::Secondary,
                        "btn-studio-nudge-right",
                        {
                            let c = st.clone();
                            move || c.studio_nudge_selected_node(step, 0.0, true)
                        },
                    )
                    .flex_1()
                    .px(px(6.0))
                    .py(px(4.0)),
                ),
        )
}

fn advanced_node_id_card(st: Store) -> View {
    let s = st.wf_studio.clone();
    let adv_open = s.inspector_advanced_open;
    card_section()
        .child(
            k::interactive_row("studio-advanced-toggle", {
                let c = st.clone();
                move || c.studio_toggle_inspector_advanced()
            })
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(k::field_label("高级设置（内部节点标识）"))
            .child(
                text(move || {
                    k::sh(if adv_open.get() {
                        "收起 ▴"
                    } else {
                        "展开 ▾"
                    })
                })
                .text_size(px(10.5))
                .text_color(t::text_muted()),
            ),
        )
        .child(when(move || adv_open.get(), {
            let st_inner = st.clone();
            let id_sig = s.sel_id_draft;
            move || {
                view()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        view()
                            .flex_row()
                            .gap(px(6.0))
                            .items_end()
                            .child(view().flex_1().min_w(px(0.0)).child(
                                k::labeled_text_field_on_change(
                                    ui_copy::STUDIO_FIELD_NODE_ID,
                                    id_sig,
                                    "例如 impl_step",
                                    "studio-ins-id",
                                    false,
                                    32.0,
                                    {
                                        let c = st_inner.clone();
                                        move |val| c.studio_set_sel_id_draft_input(val)
                                    },
                                ),
                            ))
                            .child(k::btn_small(
                                "改名",
                                k::BtnKind::Secondary,
                                "studio-rename-node-btn",
                                {
                                    let c = st_inner.clone();
                                    move || c.studio_commit_selected_rename()
                                },
                            )),
                    )
                    .child(k::text_label(
                        ui_copy::STUDIO_FIELD_NODE_ID_HINT,
                        10.2,
                        t::text_muted(),
                    ))
                    .into_element()
            }
        }))
}

fn agent_fields(st: Store) -> View {
    let s = st.wf_studio.clone();
    card_section()
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::field_label(ui_copy::STUDIO_FIELD_NODE_GOAL))
                        .child(k::btn_small(
                            "插入 {{goal}}",
                            k::BtnKind::Ghost,
                            "studio-insert-goal-var",
                            {
                                let c = st.clone();
                                move || c.studio_insert_goal_placeholder()
                            },
                        )),
                )
                .child(k::text_field_on_change(
                    ui_copy::STUDIO_FIELD_NODE_GOAL,
                    s.sel_goal,
                    "描述本节点要交付什么、边界与验收标准",
                    "studio-ins-goal",
                    true,
                    96.0,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_goal(v)
                    },
                )),
        )
        .child(k::labeled_text_field_on_change(
            ui_copy::STUDIO_FIELD_NODE_NOTES,
            s.sel_notes,
            "补充约束、重点文件或验收要点",
            "studio-ins-notes",
            true,
            52.0,
            {
                let c = st.clone();
                move |v| c.studio_set_sel_notes(v)
            },
        ))
        .child(k::labeled_text_field_on_change(
            ui_copy::STUDIO_FIELD_VERIFY_COMMANDS,
            s.sel_verify,
            "cargo test\n./verify.sh",
            "studio-ins-verify",
            true,
            60.0,
            {
                let c = st.clone();
                move |v| c.studio_set_sel_verify(v)
            },
        ))
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(k::field_label(ui_copy::STUDIO_FIELD_DRIVER))
                .child(k::select_pills_dynamic(
                    {
                        let c = st.clone();
                        move || c.studio_driver_options(true)
                    },
                    s.sel_driver_kind,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_driver(&v)
                    },
                    "studio-drv-",
                ))
                .child(k::text_field_on_change(
                    ui_copy::STUDIO_FIELD_DRIVER_CUSTOM,
                    s.sel_driver_kind,
                    ui_copy::STUDIO_FIELD_DRIVER_PLACEHOLDER,
                    "studio-ins-driver",
                    false,
                    31.0,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_driver(v)
                    },
                )),
        )
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(k::field_label(ui_copy::STUDIO_FIELD_AUTONOMY))
                .child(k::select_pills(
                    &[
                        ("", "继承"),
                        ("A1", "A1 受控"),
                        ("A2", "A2 标准"),
                        ("A3", "A3 自主"),
                    ],
                    s.sel_autonomy,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_autonomy(&v)
                    },
                    "studio-auto-",
                )),
        )
}

fn command_fields(st: Store) -> View {
    let s = st.wf_studio.clone();
    card_section()
        .child(k::labeled_text_field_on_change(
            ui_copy::STUDIO_FIELD_COMMAND,
            s.sel_command,
            "例如 cargo test --workspace 或 ./verify.sh",
            "studio-ins-command",
            true,
            72.0,
            {
                let c = st.clone();
                move |v| c.studio_set_sel_command(v)
            },
        ))
        .child(k::labeled_text_field_on_change(
            ui_copy::STUDIO_FIELD_FALLBACK_VERIFY,
            s.sel_verify,
            ui_copy::STUDIO_FIELD_FALLBACK_VERIFY_PLACEHOLDER,
            "studio-ins-verify",
            true,
            56.0,
            {
                let c = st.clone();
                move |v| c.studio_set_sel_verify(v)
            },
        ))
        .child(k::text_label(
            ui_copy::STUDIO_FIELD_COMMAND_ORDER_HINT,
            10.3,
            t::text_muted(),
        ))
}

fn mobile_fields(st: Store) -> View {
    let s = st.wf_studio.clone();
    card_section()
        .child(
            view().flex_col().gap(px(5.0))
                .child(k::field_label(ui_copy::STUDIO_FIELD_MOBILE_PLATFORM))
                .child(k::select_pills(
                    &[("ios", "iOS"), ("android", "Android")],
                    s.sel_mobile_platform,
                    {
                        let c = st.clone(); move |v| c.studio_set_sel_mobile_platform(&v)
                    },
                    "studio-mplat-",
                )),
        )
        .child(when(
            {
                let sig = s.sel_mobile_platform; move || sig.get() == "ios"
            },
            {
                let cb = st.clone();
                let sig = s.sel_mobile_scheme;
                move || k::labeled_text_field_on_change(
                    "Xcode Scheme",
                    sig,
                    ui_copy::WORKFLOW_SCHEME_PLACEHOLDER,
                    "studio-ins-mscheme",
                    false,
                    32.0,
                    {
                        let c = cb.clone();
                        move |v| c.studio_set_sel_mobile_scheme(v)
                    },
                ).into_element()
            },
        ))
        .child(
            view().flex_col().gap(px(5.0))
                .child(text({
                    let sig = s.sel_mobile_platform;
                    move || {
                        if sig.get() == "android" {
                            k::sh(ui_copy::STUDIO_FIELD_MOBILE_ID_ANDROID)
                        } else {
                            k::sh(ui_copy::STUDIO_FIELD_MOBILE_ID_IOS)
                        }
                    }
                }).text_size(px(11.0)).font_weight(FontWeight::MEDIUM).text_color(t::text_sec()))
                .child(k::text_field_on_change(
                    {
                        let sig = s.sel_mobile_platform;
                        move || {
                            if sig.get() == "android" {
                                k::sh(ui_copy::STUDIO_FIELD_MOBILE_ID_ANDROID)
                            } else {
                                k::sh(ui_copy::STUDIO_FIELD_MOBILE_ID_IOS)
                            }
                        }
                    },
                    s.sel_mobile_id,
                    ui_copy::STUDIO_FIELD_MOBILE_ID_PLACEHOLDER,
                    "studio-ins-mid",
                    false,
                    32.0,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_mobile_id(v)
                    },
                )),
        )
        .child(k::labeled_text_field_on_change(
            ui_copy::STUDIO_FIELD_MOBILE_BUILD,
            s.sel_mobile_build,
            "例如 xcodebuild -scheme ... / ./gradlew assembleDebug",
            "studio-ins-mbuild",
            true,
            50.0,
            {
                let c = st.clone();
                move |v| c.studio_set_sel_mobile_build(v)
            },
        ))
        .child(k::labeled_text_field_on_change(
            ui_copy::STUDIO_FIELD_MOBILE_STEPS,
            s.sel_mobile_steps,
            "tap_text: 登录\nassert_text: 登录成功\nscreenshot: done",
            "studio-ins-msteps",
            true,
            108.0,
            {
                let c = st.clone();
                move |v| c.studio_set_sel_mobile_steps(v)
            },
        ))
        .child(k::text_label("支持语法：tap_text: / type_text: / assert_text: / assert_not_text: / screenshot: / wait: ms，或直接写一行 JSON（如 {\"action\":\"swipe\",...}）。", 10.2, t::text_muted()))
}

fn gate_fields(st: Store) -> View {
    let s = st.wf_studio.clone();
    card_section()
        .child(k::labeled_text_field_on_change(
            ui_copy::STUDIO_FIELD_GATE_GOAL,
            s.sel_goal,
            "请确认……后放行",
            "studio-ins-goal",
            true,
            88.0,
            {
                let c = st.clone();
                move |v| c.studio_set_sel_goal(v)
            },
        ))
        .child(k::text_label(
            ui_copy::STUDIO_FIELD_GATE_HINT,
            10.8,
            t::text_sec(),
        ))
}

fn policy_fields(st: Store) -> View {
    let s = st.wf_studio.clone();
    card_section()
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(k::field_label(ui_copy::STUDIO_FIELD_AUTO_RETRY))
                .child(k::select_pills(
                    &[("0", "0 次"), ("1", "1 次"), ("2", "2 次"), ("3", "3 次")],
                    s.sel_auto_retry,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_auto_retry(&v)
                    },
                    "studio-ar-",
                )),
        )
        .child(
            view()
                .flex_col()
                .gap(px(5.0))
                .child(k::field_label(ui_copy::STUDIO_FIELD_ON_FAILURE))
                .child(k::select_pills(
                    &[("gate", "人工门禁"), ("skip", "跳过"), ("fail", "终止")],
                    s.sel_on_failure,
                    {
                        let c = st.clone();
                        move |v| c.studio_set_sel_on_failure(&v)
                    },
                    "studio-of-",
                ))
                .child(k::text_label(
                    ui_copy::STUDIO_FIELD_ON_FAILURE_HINT,
                    10.2,
                    t::text_muted(),
                )),
        )
        .child(
            view()
                .flex_row()
                .gap(px(6.0))
                .child(k::toggle_btn(
                    ui_copy::STUDIO_TOGGLE_OPTIONAL,
                    {
                        let sig = s.sel_optional;
                        move || sig.get()
                    },
                    "studio-opt-toggle",
                    {
                        let c = st.clone();
                        move || {
                            let n = !c.wf_studio.sel_optional.get();
                            c.studio_set_sel_optional(n);
                        }
                    },
                ))
                .child(k::toggle_btn(
                    "锁定锚点",
                    {
                        let sig = s.sel_locked;
                        move || sig.get()
                    },
                    "studio-locked-toggle",
                    {
                        let c = st.clone();
                        move || {
                            let n = !c.wf_studio.sel_locked.get();
                            c.studio_set_sel_locked(n);
                        }
                    },
                )),
        )
}

fn deps_fields(st: Store) -> View {
    let s = st.wf_studio.clone();
    let chips_each = each(
        {
            let s = s.clone();
            move || {
                let cur = s.selected_node.get();
                s.nodes
                    .get()
                    .into_iter()
                    .filter(|n| n.id != cur)
                    .map(|n| (n.id.clone(), n.title.clone()))
                    .collect::<Vec<(String, String)>>()
            }
        },
        |pair: &(String, String)| pair.0.clone(),
        {
            let st_items = st.clone();
            move |item: ReadSignal<(String, String)>, _| -> AnyElement {
                let dep_id = item.get().0.clone();
                let dep_lbl = item.get().1.clone();
                let dep_bg = dep_id.clone();
                let dep_bd = dep_id.clone();
                let dep_tx = dep_id.clone();
                let s = st_items.wf_studio.clone();
                k::interactive_row(&format!("studio-dep-chip-{}", dep_id), {
                    let stc = st_items.clone();
                    move || stc.studio_toggle_selected_dep(&item.get().0)
                })
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(7.0))
                .border(px(1.0))
                .bg(move || {
                    let cur = s.selected_node.get();
                    let active = s
                        .nodes
                        .get()
                        .iter()
                        .any(|n| n.id == cur && n.depends_on.contains(&dep_bg));
                    if active {
                        t::accent().opacity(0.22)
                    } else {
                        t::card()
                    }
                })
                .border_color(move || {
                    let cur = s.selected_node.get();
                    let active = s
                        .nodes
                        .get()
                        .iter()
                        .any(|n| n.id == cur && n.depends_on.contains(&dep_bd));
                    if active { t::accent() } else { t::border() }
                })
                .child(
                    text(format!("{} ({})", dep_lbl, dep_id))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            let cur = s.selected_node.get();
                            let active = s
                                .nodes
                                .get()
                                .iter()
                                .any(|n| n.id == cur && n.depends_on.contains(&dep_tx));
                            if active {
                                t::accent_soft()
                            } else {
                                t::text_sec()
                            }
                        })
                        .number_of_lines(1),
                )
                .into_element()
            }
        },
    );

    card_section()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(k::field_label("前置依赖（点击连线/切换，自动防环）"))
                .child(
                    view()
                        .flex_row()
                        .gap(px(4.0))
                        .child(k::btn_small(
                            "接末端",
                            k::BtnKind::Ghost,
                            "studio-deps-tail",
                            {
                                let c = st.clone();
                                move || c.studio_deps_preset("tail")
                            },
                        ))
                        .child(k::btn_small(
                            "起点",
                            k::BtnKind::Ghost,
                            "studio-deps-root",
                            {
                                let c = st.clone();
                                move || c.studio_deps_preset("root")
                            },
                        )),
                ),
        )
        .child(view().flex_row().flex_wrap().gap(px(5.0)).child(chips_each))
}

fn runtime_node_card(st: Store, window_id: &str) -> View {
    let win_rt = window_id.to_string();
    let s = st.wf_studio.clone();
    let info_text = {
        let s = s.clone();
        move || {
            let id = s.selected_node.get();
            if let Some(r) = s.runtime_map.get().get(&id) {
                let mut base = format!(
                    "状态：{} · 尝试 {} 次",
                    crate::state::node_status_zh(&r.status),
                    r.attempt
                );
                if !r.child_status.is_empty() {
                    base.push_str(&format!(" · 子任务 {}", r.child_status));
                }
                if r.child_open_gates > 0 {
                    base.push_str(&format!(" · 子门禁 {} 个待裁决", r.child_open_gates));
                }
                base
            } else {
                String::new()
            }
        }
    };
    let summary_text = {
        let s = s.clone();
        move || {
            let id = s.selected_node.get();
            s.runtime_map
                .get()
                .get(&id)
                .map(|r| r.summary.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "暂无运行摘要".into())
        }
    };

    let has_child_task = {
        let s = s.clone();
        move || {
            let id = s.selected_node.get();
            s.runtime_map
                .get()
                .get(&id)
                .map(|r| !r.child_task_id.is_empty())
                .unwrap_or(false)
        }
    };
    let can_retry_now = {
        let s = s.clone();
        move || {
            if s.busy.get() {
                return false;
            }
            let id = s.selected_node.get();
            s.runtime_map
                .get()
                .get(&id)
                .map(|r| r.status != "running")
                .unwrap_or(false)
        }
    };
    let can_cancel_now = {
        let s = s.clone();
        move || {
            if s.busy.get() {
                return false;
            }
            let id = s.selected_node.get();
            s.runtime_map
                .get()
                .get(&id)
                .map(|r| matches!(r.status.as_str(), "running" | "queued"))
                .unwrap_or(false)
        }
    };

    card_section()
        .child(k::field_label("实例运行态（实时轮询）"))
        .child(
            text(info_text)
                .text_size(px(11.2))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t::accent_soft()),
        )
        .child(
            text(summary_text)
                .text_size(px(10.8))
                .line_height(px(15.0))
                .text_color(t::text_sec())
                .number_of_lines(4),
        )
        .child(
            view()
                .flex_row()
                .gap(px(6.0))
                .child(
                    k::btn_small(
                        "打开子任务",
                        k::BtnKind::Secondary,
                        "studio-open-child-btn",
                        {
                            let c = st.clone();
                            move || {
                                let id = c.wf_studio.selected_node.get();
                                if let Some(r) = c.wf_studio.runtime_map.get().get(&id)
                                    && !r.child_task_id.is_empty()
                                {
                                    c.select_task(&r.child_task_id);
                                }
                            }
                        },
                    )
                    .disabled(move || !has_child_task())
                    .opacity(move || if has_child_task() { 1.0_f32 } else { 0.45_f32 })
                    .accessibility_state(move || AccessibilityState {
                        disabled: !has_child_task(),
                        ..Default::default()
                    }),
                )
                .child(
                    k::btn_small(
                        "立即重跑",
                        k::BtnKind::Primary,
                        "studio-retry-live-node",
                        {
                            let c = st.clone();
                            move || {
                                if !can_retry_now() {
                                    return;
                                }
                                let id = c.wf_studio.selected_node.get();
                                if !id.is_empty() {
                                    c.studio_retry_live_node(&id, false);
                                }
                            }
                        },
                    )
                    .disabled(move || !can_retry_now())
                    .opacity(move || if can_retry_now() { 1.0_f32 } else { 0.45_f32 })
                    .accessibility_state(move || AccessibilityState {
                        disabled: !can_retry_now(),
                        ..Default::default()
                    }),
                )
                .child(
                    k::btn_small(
                        "取消运行",
                        k::BtnKind::Ghost,
                        "studio-cancel-live-node",
                        {
                            let c = st.clone();
                            let w = win_rt;
                            move || {
                                if !can_cancel_now() {
                                    return;
                                }
                                let id = c.wf_studio.selected_node.get();
                                if !id.is_empty() {
                                    c.studio_set_window_hint(&w);
                                    c.studio_request_cancel_live_node(&id);
                                }
                            }
                        },
                    )
                    .disabled(move || !can_cancel_now())
                    .opacity(move || if can_cancel_now() { 1.0_f32 } else { 0.45_f32 })
                    .accessibility_state(move || AccessibilityState {
                        disabled: !can_cancel_now(),
                        ..Default::default()
                    }),
                ),
        )
}
