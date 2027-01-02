use crate::state::Store;
use crate::theme as t;
use crate::types::{GateRecord, TimelineItem};
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_base::{MarkdownOptions, text_view};
use nsh_core::prelude::*;
use std::sync::Arc;

pub fn task_workspace(st: Store) -> View {
    let st_has_sel = st.clone();
    let st_no_sel = st.clone();
    let st_body = st.clone();
    let st_empty = st;
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .bg(t::bg())
        .child(when(
            move || !st_has_sel.nav.selected_id.get().trim().is_empty(),
            move || {
                view()
                    .flex_1()
                    .h_full()
                    .w_full()
                    .flex_col()
                    .child(workspace_header(st_body.clone()))
                    .child(sub_tabs_bar(st_body.clone()))
                    .child(gate_strip(st_body.clone()))
                    .child(
                        view()
                            .flex_1()
                            .h_full()
                            .w_full()
                            .px(px(20.0))
                            .pb(px(14.0))
                            .child(detail_router(st_body.clone())),
                    )
                    .into_element()
            },
        ))
        .child(when(
            move || st_no_sel.nav.selected_id.get().trim().is_empty(),
            move || empty_workspace_onboarding(st_empty.clone()).into_element(),
        ))
}

fn empty_workspace_onboarding(st: Store) -> View {
    let st_new = st.clone();
    let st_omni = st.clone();
    let st_pool = st.clone();
    view()
        .test_id("empty-workspace-onboarding")
        .flex_1()
        .w_full()
        .h_full()
        .items_center()
        .justify_center()
        .p(px(28.0))
        .child(
            card()
                .max_w(px(560.0))
                .w_full()
                .p(px(28.0))
                .flex_col()
                .gap(px(14.0))
                .child(k::pill("准备就绪", "accent"))
                .child(k::heading("开始你的第一个自主任务", 18.0))
                .child(
                    text("在左侧选择已有任务，或立即创建一个新任务、打开快速派发面板，也可以先导入本地工程目录到工作区池。")
                        .text_size(px(12.8))
                        .text_color(t::text_sec())
                        .line_height(px(20.0)),
                )
                .child(
                    view()
                        .pt(px(6.0))
                        .flex_row()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(k::btn(
                            "新建任务 (⌘N)",
                            k::BtnKind::Primary,
                            "btn-onboarding-new-task",
                            move || st_new.open_composer(),
                        ))
                        .child(k::btn(
                            "快速派发 (⌘K)",
                            k::BtnKind::Secondary,
                            "btn-onboarding-omni",
                            move || {
                                st_omni.open_omni();
                            },
                        ))
                        .child(k::btn(
                            "导入本地工程",
                            k::BtnKind::Ghost,
                            "btn-onboarding-import-project",
                            move || {
                                st_pool.open_pool_import();
                            },
                        )),
                ),
        )
}

fn display_title(st: &Store) -> String {
    let l = st.mission.ledger.get();
    if !l.task.title.is_empty() {
        return l.task.title.clone();
    }
    let sel = st.nav.selected_id.get();
    st.nav
        .overview
        .get()
        .missions
        .iter()
        .find(|m| m.id == sel)
        .map(|m| m.title.clone())
        .unwrap_or_else(|| "选择或新建一个任务".to_string())
}

fn current_task_driver(st: &Store) -> String {
    let sel = st.nav.selected_id.get();
    let l = st.mission.ledger.get();
    if l.task.id == sel && !l.task.driver_kind.is_empty() {
        return l.task.driver_kind.clone();
    }
    st.nav
        .overview
        .get()
        .missions
        .iter()
        .find(|m| m.id == sel)
        .map(|m| m.driver_kind.clone())
        .unwrap_or_default()
}

pub(crate) fn current_task_lifecycle_state(st: &Store) -> (String, bool, bool) {
    let sel = st.nav.selected_id.get();
    let l = st.mission.ledger.get();
    if l.task.id == sel && !l.task.status.is_empty() {
        return (
            l.task.status.clone(),
            l.task.archived_at.is_some(),
            l.steer_queue.turn_in_flight,
        );
    }
    let ov = st.nav.overview.get();
    let ov_item = ov.missions.iter().find(|m| m.id == sel);
    let status = ov_item
        .map(|m| m.status.clone())
        .unwrap_or_else(|| l.task.status.clone());
    let archived = if l.task.id == sel {
        l.task.archived_at.is_some()
    } else {
        ov_item.and_then(|m| m.archived_at).is_some()
    };
    let in_flight = l.task.id == sel && l.steer_queue.turn_in_flight;
    (status, archived, in_flight)
}

fn workspace_header(st: Store) -> View {
    let st_diff_win = st.clone();
    let st_mob = st.clone();
    let st_title = st.clone();
    let st_cwd = st.clone();
    let st_meta = st.clone();
    let st_spill = st.clone();
    let st_mpill = st.clone();
    let st_sw_cond = st.clone();
    let st_sw_omp = st.clone();
    let st_sw_acp = st.clone();
    let st_lifecycle = st.clone();
    let st_wt_cond = st.clone();
    let st_wt_open = st.clone();
    let st_wt_rm = st.clone();
    let st_path_toggle = st.clone();
    let st_path_target = st.clone();
    let st_ctx_cond = st.clone();
    let st_ctx_txt = st.clone();
    let st_ctx_col = st.clone();

    view()
        .w_full()
        .flex_col()
        .px(px(20.0))
        .pt(px(14.0))
        .pb(px(0.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(14.0))
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(9.0))
                                .child(
                                    text(move || k::sh(display_title(&st_title)))
                                        .text_size(px(17.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(t::text())
                                        .number_of_lines(1)
                                        .flex_shrink(1.0),
                                )
                                .child(k::status_pill_dynamic(move || {
                                    let sel = st_spill.nav.selected_id.get();
                                    st_spill
                                        .nav
                                        .overview
                                        .get()
                                        .missions
                                        .iter()
                                        .find(|m| m.id == sel)
                                        .map(|m| m.status.clone())
                                        .unwrap_or_else(|| {
                                            st_spill.mission.ledger.get().task.status.clone()
                                        })
                                }))
                                .child(
                                    view()
                                        .px(px(8.0))
                                        .py(px(2.5))
                                        .rounded(px(6.0))
                                        .bg(t::chip_bg())
                                        .child(
                                            text(move || {
                                                let l = st_mpill.mission.ledger.get();
                                                let mode: &str = if l.task.mode.is_empty() {
                                                    l.mode.as_str()
                                                } else {
                                                    l.task.mode.as_str()
                                                };
                                                let label =
                                                    workstation_desktop_core::task_mode_label_zh(
                                                        mode,
                                                    );
                                                let drv = crate::timeline::driver_label(
                                                    &l.task.driver_kind,
                                                );
                                                let badge = workstation_desktop_core::format_model_reasoning_badge(
                                                    l.task.model.as_deref(),
                                                    l.task.reasoning_effort.as_deref(),
                                                );
                                                match badge {
                                                    Some(b) => k::sh(format!("{label} · {drv} · {b}")),
                                                    None => k::sh(format!("{label} · {drv}")),
                                                }
                                            })
                                            .text_size(px(10.5))
                                            .font_family("SF Mono, Menlo, monospace")
                                            .text_color(t::accent_soft()),
                                        ),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(12.0))
                                .child(path_launcher_control(
                                    st_cwd,
                                    st.diff.workspace_path_menu_open,
                                    move || st_path_toggle.toggle_workspace_path_menu(),
                                    move || st_path_target.active_workspace_path(),
                                    "workspace-",
                                    52,
                                ))
                                .child(
                                    text(move || {
                                        let l = st_meta.mission.ledger.get();
                                        k::sh(format_workspace_header_meta(&l))
                                    })
                                    .text_size(px(11.0))
                                    .font_family("SF Mono, Menlo, monospace")
                                    .text_color(t::text_sec())
                                    .number_of_lines(1),
                                )
                                .child(when(
                                    move || {
                                        workspace_context_meter(&st_ctx_cond.mission.ledger.get())
                                            .is_some()
                                    },
                                    move || {
                                        let st_t = st_ctx_txt.clone();
                                        let st_c = st_ctx_col.clone();
                                        text(move || {
                                            k::sh(
                                                workspace_context_meter(&st_t.mission.ledger.get())
                                                    .map(|m| m.label)
                                                    .unwrap_or_default(),
                                            )
                                        })
                                        .text_size(px(11.0))
                                        .font_family("SF Mono, Menlo, monospace")
                                        .text_color(move || {
                                            if workspace_context_meter(&st_c.mission.ledger.get())
                                                .map(|m| m.is_warning)
                                                .unwrap_or(false)
                                            {
                                                t::warn()
                                            } else {
                                                t::text_sec()
                                            }
                                        })
                                        .number_of_lines(1)
                                        .into_element()
                                    },
                                ))
                                .child(when(
                                    {
                                        let sc = st_wt_cond.clone();
                                        move || {
                                            let l = sc.mission.ledger.get();
                                            l.task
                                                .worktree_path
                                                .as_deref()
                                                .is_some_and(|p| !p.is_empty())
                                        }
                                    },
                                    move || {
                                        let st_o = st_wt_open.clone();
                                        let st_r = st_wt_rm.clone();
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(k::pill("Worktree", "accent"))
                                            .child(k::btn_small(
                                                "Finder 打开",
                                                k::BtnKind::Ghost,
                                                "btn-task-worktree-open",
                                                move || {
                                                    st_o.open_task_worktree_in_finder();
                                                },
                                            ))
                                            .child(k::btn_small(
                                                "清理 Worktree",
                                                k::BtnKind::Ghost,
                                                "btn-task-worktree-remove",
                                                move || {
                                                    let tid = st_r.nav.selected_id.get();
                                                    st_r.remove_task_worktree(&tid, false);
                                                },
                                            ))
                                            .into_element()
                                    },
                                )),
                        ),
                )
                .child(
                    view()
                        .flex_none()
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .child(k::btn_small(
                            "改动 Diff ↗",
                            k::BtnKind::Secondary,
                            "btn-task-diff-window",
                            move || {
                                st_diff_win.open_diff_window();
                            },
                        ))
                        .child(when(
                            {
                                let st_mob_c = st.clone();
                                move || {
                                    st_mob_c.supports_feature(
                                        workstation_desktop_core::DesktopFeature::MobileVerify,
                                    )
                                }
                            },
                            move || {
                                let st_m = st_mob.clone();
                                k::btn_small_loading(
                                    "移动验证",
                                    "验证中…",
                                    st_m.mobile.mobile_busy,
                                    k::BtnKind::Secondary,
                                    "btn-task-run-mobile",
                                    move || {
                                        st_m.set_detail_tab("verify");
                                        st_m.run_mobile_for_task();
                                    },
                                )
                                .into_element()
                            },
                        ))
                        .child(lifecycle_action_controls(st_lifecycle)),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .mt(px(12.0))
                .py(px(10.0))
                .border_t(px(1.0))
                .border_color(t::hairline())
                .child(pipeline_rail(st.clone()))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(k::text_label("跨 Harness", 10.5, t::text_muted()))
                        .child(when(
                            {
                                let sc = st_sw_cond.clone();
                                move || current_task_driver(&sc).starts_with("acp")
                            },
                            move || {
                                let st_o = st_sw_omp.clone();
                                k::btn_small(
                                    "切回 omp",
                                    k::BtnKind::Ghost,
                                    "btn-switch-omp",
                                    move || {
                                        st_o.switch_harness("omp-rpc");
                                    },
                                )
                                .into_element()
                            },
                        ))
                        .child(when(
                            move || !current_task_driver(&st_sw_cond).starts_with("acp"),
                            move || {
                                let st_a = st_sw_acp.clone();
                                k::btn_small(
                                    "交给 ACP 续跑",
                                    k::BtnKind::Ghost,
                                    "btn-switch-acp",
                                    move || {
                                        st_a.switch_harness("acp");
                                    },
                                )
                                .into_element()
                            },
                        )),
                ),
        )
}

pub(crate) fn path_launcher_control(
    st: Store,
    open_sig: Signal<bool>,
    on_toggle: impl Fn() + 'static,
    target_path: impl Fn() -> String + 'static,
    id_prefix: &str,
    max_chars: usize,
) -> View {
    let target_rc = std::rc::Rc::new(target_path);
    let target_pill = target_rc.clone();
    let target_ed = target_rc.clone();
    let target_finder = target_rc.clone();
    let target_copy = target_rc.clone();

    let st_ed_list = st.clone();
    let st_ed_has = st.clone();
    let st_ed_click = st.clone();
    let st_finder = st.clone();
    let st_copy = st.clone();
    let prefix = id_prefix.to_string();
    let prefix_menu = prefix.clone();

    view()
        .relative()
        .flex_col()
        .gap(px(4.0))
        .child(
            k::interactive_row(&format!("{prefix}btn-path-menu"), on_toggle)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(8.0))
                .py(px(3.5))
                .rounded(px(7.0))
                .bg(t::well())
                .border(px(1.0))
                .border_color(t::border())
                .hover(|s| s.bg(t::hover_tint(0.08)))
                .child(
                    text(move || {
                        let raw = target_pill();
                        let display = if raw.trim().is_empty() {
                            "未选择目录".to_string()
                        } else {
                            crate::timeline::truncate_chars(&raw, max_chars)
                        };
                        k::sh(format!("📁 {display} ▾"))
                    })
                    .text_size(px(11.0))
                    .font_family("SF Mono, Menlo, monospace")
                    .text_color(t::text_sec())
                    .number_of_lines(1),
                ),
        )
        .child(when(
            move || open_sig.get(),
            move || {
                let st_el = st_ed_list.clone();
                let st_eh = st_ed_has.clone();
                let st_ec = st_ed_click.clone();
                let st_f = st_finder.clone();
                let st_c = st_copy.clone();
                let t_ed = target_ed.clone();
                let t_f = target_finder.clone();
                let t_c = target_copy.clone();
                let p_ed = prefix_menu.clone();
                let p_f = prefix_menu.clone();
                let p_c = prefix_menu.clone();

                view()
                    .w(px(216.0))
                    .flex_col()
                    .gap(px(2.0))
                    .p(px(5.0))
                    .rounded(px(10.0))
                    .bg(t::modal_bg())
                    .border(px(1.0))
                    .border_color(t::modal_border())
                    .test_id(&format!("{prefix_menu}path-menu-popover"))
                    .child(each(
                        move || st_el.diff.detected_editors.get(),
                        |ed: &crate::editor::DetectedEditor| ed.id.to_string(),
                        move |item: ReadSignal<crate::editor::DetectedEditor>, _| -> AnyElement {
                            let ed = item.get();
                            let ed_id = ed.id;
                            let ed_name = ed.name;
                            let st_click = st_ec.clone();
                            let t_click = t_ed.clone();
                            k::interactive_row(&format!("{p_ed}menu-open-{ed_id}"), move || {
                                let p = t_click();
                                st_click.open_path_in_editor(ed_id, &p);
                            })
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .px(px(8.0))
                            .py(px(5.5))
                            .rounded(px(6.0))
                            .hover(|s| s.bg(t::hover_tint(0.08)))
                            .child(k::text_label(format!("Open in {ed_name}"), 11.8, t::text()))
                            .into_element()
                        },
                    ))
                    .child(when(
                        move || !st_eh.diff.detected_editors.get().is_empty(),
                        || {
                            view()
                                .w_full()
                                .h(px(1.0))
                                .my(px(2.0))
                                .bg(t::hairline())
                                .into_element()
                        },
                    ))
                    .child(
                        k::interactive_row(&format!("{p_f}menu-reveal-finder"), move || {
                            let p = t_f();
                            st_f.reveal_path_in_finder(&p);
                        })
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .px(px(8.0))
                        .py(px(5.5))
                        .rounded(px(6.0))
                        .hover(|s| s.bg(t::hover_tint(0.08)))
                        .child(k::text_label(
                            "Reveal in Finder",
                            11.8,
                            t::text(),
                        )),
                    )
                    .child(
                        k::interactive_row(&format!("{p_c}menu-copy-path"), move || {
                            let p = t_c();
                            st_c.copy_path_to_clipboard(&p);
                        })
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(7.0))
                        .px(px(8.0))
                        .py(px(5.5))
                        .rounded(px(6.0))
                        .hover(|s| s.bg(t::hover_tint(0.08)))
                        .child(k::text_label(
                            "Copy Path",
                            11.8,
                            t::text(),
                        )),
                    )
                    .into_element()
            },
        ))
}

fn lifecycle_action_btn(
    st: Store,
    action_key: &'static str,
    label: &'static str,
    busy_label: &'static str,
    kind: k::BtnKind,
    test_id: &'static str,
    on_press: impl Fn(Store, String) + 'static,
) -> nsh_base::ButtonElement {
    let (base_bg, hover_bg, fg, border, weight) = match kind {
        k::BtnKind::Primary => (
            t::accent(),
            t::accent_hover(),
            t::accent_ink(),
            t::primary_border(),
            FontWeight::SEMIBOLD,
        ),
        k::BtnKind::Secondary => (
            t::btn_sec(),
            t::btn_sec_hover(),
            t::text(),
            t::border(),
            FontWeight::MEDIUM,
        ),
        k::BtnKind::Ghost => (
            t::hover_tint(0.0),
            t::hover_tint(0.065),
            t::text_sec(),
            t::hover_tint(0.0),
            FontWeight::MEDIUM,
        ),
        k::BtnKind::Danger => (
            t::bad().opacity(0.10),
            t::bad().opacity(0.19),
            t::tone_color("bad"),
            t::bad().opacity(0.25),
            FontWeight::MEDIUM,
        ),
        k::BtnKind::Ok => (
            t::ok().opacity(0.12),
            t::ok().opacity(0.21),
            t::tone_color("ok"),
            t::ok().opacity(0.28),
            FontWeight::MEDIUM,
        ),
    };
    let st_dis = st.clone();
    let st_op = st.clone();
    let st_a11y = st.clone();
    let st_hov = st.clone();
    let st_act = st.clone();
    let st_press = st.clone();
    let st_dot = st.clone();
    let st_txt = st;

    nsh_base::button()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .border_curve(BorderCurve::Continuous)
        .bg(base_bg)
        .border(px(1.0))
        .border_color(border)
        .cursor_pointer()
        .disabled(move || {
            let tid = st_dis.nav.selected_id.get();
            st_dis.is_task_lifecycle_busy(&tid)
        })
        .opacity(move || {
            let tid = st_op.nav.selected_id.get();
            if st_op.is_task_lifecycle_busy(&tid) {
                0.45_f32
            } else {
                1.0_f32
            }
        })
        .accessibility_state(move || {
            let tid = st_a11y.nav.selected_id.get();
            let active = st_a11y.task_lifecycle_busy_action(&tid);
            nsh_core::AccessibilityState {
                busy: active == Some(action_key),
                disabled: active.is_some(),
                ..Default::default()
            }
        })
        .transition_all()
        .duration(160.0)
        .ease_bezier(0.23, 1.0, 0.32, 1.0)
        .hover(move |s| {
            let tid = st_hov.nav.selected_id.get();
            if st_hov.is_task_lifecycle_busy(&tid) {
                s
            } else {
                s.bg(hover_bg)
            }
        })
        .focus_visible(|s| {
            s.ring(px(2.0))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .active(move |s| {
            let tid = st_act.nav.selected_id.get();
            if st_act.is_task_lifecycle_busy(&tid) {
                s
            } else {
                s.scale(0.97).opacity(0.92)
            }
        })
        .on_press(move || {
            let tid = st_press.nav.selected_id.get();
            if !st_press.is_task_lifecycle_busy(&tid) {
                on_press(st_press.clone(), tid);
            }
        })
        .child(when(
            move || {
                let tid = st_dot.nav.selected_id.get();
                st_dot.task_lifecycle_busy_action(&tid) == Some(action_key)
            },
            move || {
                view()
                    .size(px(6.0))
                    .rounded_full()
                    .bg(fg)
                    .animate_pulse()
                    .flex_none()
                    .into_element()
            },
        ))
        .child(
            text(move || {
                let tid = st_txt.nav.selected_id.get();
                if st_txt.task_lifecycle_busy_action(&tid) == Some(action_key) {
                    k::sh(busy_label)
                } else {
                    k::sh(label)
                }
            })
            .text_size(px(11.5))
            .font_weight(weight)
            .text_color(fg)
            .number_of_lines(1),
        )
        .test_id(test_id)
}

fn lifecycle_action_controls(st: Store) -> View {
    let st_c_act = st.clone();
    let st_b_act = st.clone();
    let st_c_pau = st.clone();
    let st_b_pau = st.clone();
    let st_c_ret = st.clone();
    let st_b_ret = st.clone();
    let st_c_ver = st.clone();
    let st_b_ver = st.clone();
    let st_c_arc = st.clone();
    let st_b_arc = st.clone();
    let st_c_res = st.clone();
    let st_b_res = st.clone();
    let st_c_can = st.clone();
    let st_b_can = st.clone();

    view()
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .child(when(
            move || {
                let (status, archived, in_flight) = current_task_lifecycle_state(&st_c_act);
                workstation_desktop_core::derive_task_lifecycle_actions(
                    &status, archived, in_flight,
                )
                .can_interrupt_and_pause
            },
            move || {
                let st_int = st_b_act.clone();
                let st_pau = st_b_act.clone();
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .child(lifecycle_action_btn(
                        st_int,
                        "interrupt",
                        "停止本轮",
                        "正在停止…",
                        k::BtnKind::Secondary,
                        "btn-interrupt-turn",
                        move |s, tid| s.interrupt_turn(&tid),
                    ))
                    .child(lifecycle_action_btn(
                        st_pau,
                        "pause",
                        "暂停",
                        "正在暂停…",
                        k::BtnKind::Secondary,
                        "btn-pause-task",
                        move |s, tid| s.pause_or_resume_task(&tid, true),
                    ))
                    .into_element()
            },
        ))
        .child(when(
            move || {
                let (status, archived, in_flight) = current_task_lifecycle_state(&st_c_pau);
                workstation_desktop_core::derive_task_lifecycle_actions(
                    &status, archived, in_flight,
                )
                .can_resume
            },
            move || {
                lifecycle_action_btn(
                    st_b_pau.clone(),
                    "resume",
                    "继续运行",
                    "正在恢复…",
                    k::BtnKind::Primary,
                    "btn-resume-task",
                    move |s, tid| s.pause_or_resume_task(&tid, false),
                )
                .into_element()
            },
        ))
        .child(when(
            move || {
                let (status, archived, in_flight) = current_task_lifecycle_state(&st_c_ret);
                workstation_desktop_core::derive_task_lifecycle_actions(
                    &status, archived, in_flight,
                )
                .can_retry
            },
            move || {
                lifecycle_action_btn(
                    st_b_ret.clone(),
                    "retry",
                    "重试",
                    "正在重试…",
                    k::BtnKind::Primary,
                    "btn-retry-task",
                    move |s, tid| s.retry_task(&tid),
                )
                .into_element()
            },
        ))
        .child(when(
            move || {
                let (status, archived, in_flight) = current_task_lifecycle_state(&st_c_ver);
                workstation_desktop_core::derive_task_lifecycle_actions(
                    &status, archived, in_flight,
                )
                .can_verify
            },
            move || {
                lifecycle_action_btn(
                    st_b_ver.clone(),
                    "verify",
                    "立即验证",
                    "正在验证…",
                    k::BtnKind::Secondary,
                    "btn-verify-task",
                    move |s, tid| s.run_verify(&tid),
                )
                .into_element()
            },
        ))
        .child(when(
            move || {
                let (status, archived, in_flight) = current_task_lifecycle_state(&st_c_arc);
                workstation_desktop_core::derive_task_lifecycle_actions(
                    &status, archived, in_flight,
                )
                .can_archive
            },
            move || {
                lifecycle_action_btn(
                    st_b_arc.clone(),
                    "archive",
                    "归档",
                    "正在归档…",
                    k::BtnKind::Secondary,
                    "btn-archive-task",
                    move |s, tid| s.set_task_archived(&tid, true),
                )
                .into_element()
            },
        ))
        .child(when(
            move || {
                let (status, archived, in_flight) = current_task_lifecycle_state(&st_c_res);
                workstation_desktop_core::derive_task_lifecycle_actions(
                    &status, archived, in_flight,
                )
                .can_restore
            },
            move || {
                lifecycle_action_btn(
                    st_b_res.clone(),
                    "restore",
                    "恢复",
                    "正在恢复…",
                    k::BtnKind::Secondary,
                    "btn-restore-task",
                    move |s, tid| s.set_task_archived(&tid, false),
                )
                .into_element()
            },
        ))
        .child(when(
            move || {
                let (status, archived, in_flight) = current_task_lifecycle_state(&st_c_can);
                workstation_desktop_core::derive_task_lifecycle_actions(
                    &status, archived, in_flight,
                )
                .can_cancel
            },
            move || {
                let st_can = st_b_can.clone();
                k::btn_small(
                    "取消任务",
                    k::BtnKind::Danger,
                    "btn-cancel-task",
                    move || {
                        let tid = st_can.nav.selected_id.get();
                        st_can.request_cancel_task(&tid);
                    },
                )
                .into_element()
            },
        ))
}

pub(crate) fn pipeline_now(st: &Store) -> [crate::store_logic::StageState; 4] {
    let l = st.mission.ledger.get();
    let sel = st.nav.selected_id.get();
    let status_owned;
    let status: &str = if !l.task.status.is_empty() {
        &l.task.status
    } else {
        let ov = st.nav.overview.get();
        status_owned = ov
            .missions
            .iter()
            .find(|m| m.id == sel)
            .map(|m| m.status.clone())
            .unwrap_or_default();
        &status_owned
    };
    if let Some(g) = l.open_gates.first() {
        let mut hint =
            String::with_capacity(l.phase_text.len() + g.title.len() + g.summary.len() + 2);
        hint.push_str(&l.phase_text);
        hint.push(' ');
        hint.push_str(&g.title);
        hint.push(' ');
        hint.push_str(&g.summary);
        crate::store_logic::mission_pipeline(status, &hint)
    } else {
        crate::store_logic::mission_pipeline(status, &l.phase_text)
    }
}

fn node_colors(
    s: crate::store_logic::StageState,
) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor, String) {
    use crate::store_logic::StageState::*;
    match s {
        Done => (
            t::ok().opacity(0.14),
            t::ok().opacity(0.5),
            t::tone_color("ok"),
            "✓".to_string(),
        ),
        Active => (t::accent(), t::accent(), t::accent_ink(), String::new()),
        Failed => (
            t::bad().opacity(0.14),
            t::bad().opacity(0.5),
            t::tone_color("bad"),
            "!".to_string(),
        ),
        Blocked => (
            t::warn().opacity(0.14),
            t::warn().opacity(0.6),
            t::warn(),
            "◆".to_string(),
        ),
        Pending => (t::sub_card(), t::border(), t::text_muted(), String::new()),
    }
}

fn pipeline_rail(st: Store) -> View {
    use crate::store_logic::{PIPELINE_STAGE_LABELS, StageState};
    let mut row = view().flex_row().items_center();
    for (i, label) in PIPELINE_STAGE_LABELS.iter().enumerate() {
        if i > 0 {
            let st_conn = st.clone();
            row = row.child(view().w(px(26.0)).h(px(2.0)).rounded_full().mx(px(8.0)).bg(
                move || {
                    if pipeline_now(&st_conn)[i - 1] == StageState::Done {
                        t::ok().opacity(0.55)
                    } else {
                        t::border()
                    }
                },
            ));
        }
        let st_nb = st.clone();
        let st_nbg = st.clone();
        let st_nt = st.clone();
        let st_ntc = st.clone();
        let st_lbl = st.clone();
        row = row.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .w(px(20.0))
                        .h(px(20.0))
                        .rounded_full()
                        .items_center()
                        .justify_center()
                        .bg(move || node_colors(pipeline_now(&st_nbg)[i]).0)
                        .border(px(1.0))
                        .border_color(move || node_colors(pipeline_now(&st_nb)[i]).1)
                        .child(
                            text(move || match pipeline_now(&st_nt)[i] {
                                StageState::Done => k::sh("✓"),
                                StageState::Failed => k::sh("!"),
                                StageState::Blocked => k::sh("◆"),
                                _ => k::sh(format!("{}", i + 1)),
                            })
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(move || node_colors(pipeline_now(&st_ntc)[i]).2),
                        ),
                )
                .child(
                    text((*label).to_string())
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || match pipeline_now(&st_lbl)[i] {
                            StageState::Active => t::accent_soft(),
                            StageState::Done => t::text_sec(),
                            StageState::Blocked => t::warn(),
                            StageState::Failed => t::tone_color("bad"),
                            StageState::Pending => t::text_muted(),
                        }),
                ),
        );
    }
    row
}

fn sub_tabs_bar(st: Store) -> View {
    let st_s = st.clone();
    let st_c = st.clone();
    let st_v = st.clone();
    let st_x = st.clone();
    let st_term = st.clone();
    let st_q = st.clone();

    view()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(20.0))
        .border_b(px(1.0))
        .border_color(t::hairline())
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(sub_tab_btn("会话与执行流", "session", "tab-session", st_s))
                .child(sub_tab_btn("代码改动 Diff", "changes", "tab-changes", st_c))
                .child(sub_tab_btn("移动端验证", "verify", "tab-verify", st_v))
                .child(sub_tab_btn("计划与上下文", "context", "tab-context", st_x))
                .child(sub_tab_btn("内嵌终端", "terminal", "tab-terminal", st_term)),
        )
        .child(
            text(move || {
                let l = st_q.mission.ledger.get();
                let n = l.open_gates.len() + l.child_open_gates.len();
                if n > 0 {
                    k::sh(format!("◆ {n} 个门禁待裁决 · 跨标签置顶"))
                } else {
                    k::sh("跨 Harness 上下文胶囊就绪".to_string())
                }
            })
            .text_size(px(11.0))
            .text_color(t::text_muted()),
        )
}

fn sub_tab_btn(label: &str, id: &str, tid: &str, st: Store) -> nsh_base::ButtonElement {
    let st_act = st.clone();
    let st_press = st.clone();
    let id_act = id.to_string();
    let id_press = id.to_string();
    k::tab_btn(
        label.to_string(),
        move || st_act.mission.detail_tab.get() == id_act,
        tid,
        move || st_press.set_detail_tab(&id_press),
    )
}

fn detail_router(st: Store) -> AnyElement {
    let st_session = st.clone();
    let st_changes = st.clone();
    let st_verify = st.clone();
    let st_ctx = st.clone();
    let st_term = st.clone();

    view()
        .flex_1()
        .h_full()
        .pt(px(12.0))
        .child(when(
            move || st_session.mission.detail_tab.get() == "session",
            move || session_tab(st_session.clone()).into_element(),
        ))
        .child(when(
            move || st_changes.mission.detail_tab.get() == "changes",
            move || changes_tab(st_changes.clone()).into_element(),
        ))
        .child(when(
            move || st_verify.mission.detail_tab.get() == "verify",
            move || super::pool_mobile::task_verify_tab(st_verify.clone()).into_element(),
        ))
        .child(when(
            move || st_ctx.mission.detail_tab.get() == "context",
            move || super::context_panel::context_tab(st_ctx.clone()).into_element(),
        ))
        .child(when(
            move || st_term.mission.detail_tab.get() == "terminal",
            move || {
                super::terminal_view::terminal_panel(st_term.clone(), None, false).into_element()
            },
        ))
        .into_element()
}

fn changes_tab(st: Store) -> View {
    let st_refresh = st.clone();
    super::diff_panel::diff_panel(
        st.diff.diff_files,
        st.diff.diff_patch,
        st.diff.diff_summary,
        st.diff.diff_sel,
        st.diff.diff_all_files,
        st.diff.diff_layout,
        st.diff.diff_loading,
        st.diff.diff_error,
        "工作区干净 · 暂无文件差异",
        "任务产生代码改动或修改文件后，可在此查看 Split / Unified Diff 并执行暂存与评审",
        move || st_refresh.load_diff(),
        Some(|s: Store| s.open_diff_window()),
        st,
        "local-",
        true,
    )
}

fn session_tab(st: Store) -> View {
    let st_ng = st.clone();
    let st_lerr_c = st.clone();
    let st_lerr_b = st.clone();
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(10.0))
        .child(
            k::live_alert()
                .w_full()
                .test_id("ledger-error-live")
                .child(when(
                    move || st_lerr_c.mission.ledger_state.get().is_error(),
                    move || {
                        let msg = st_lerr_b
                            .mission
                            .ledger_state
                            .get()
                            .error_message()
                            .unwrap_or("加载任务详情失败")
                            .to_string();
                        let st_retry = st_lerr_b.clone();
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .px(px(12.0))
                            .py(px(8.0))
                            .rounded(px(9.0))
                            .bg(t::tone_bg("bad"))
                            .border(px(1.0))
                            .border_color(t::bad().opacity(0.35))
                            .test_id("ledger-error-banner")
                            .child(k::text_label(
                                format!("任务详情加载失败：{msg}"),
                                11.5,
                                t::bad(),
                            ))
                            .child(k::btn_small(
                                "重试",
                                k::BtnKind::Secondary,
                                "btn-ledger-retry",
                                move || st_retry.refresh_ledger(),
                            ))
                            .into_element()
                    },
                )),
        )
        .child(when(
            move || {
                let l = st_ng.mission.ledger.get();
                !l.task.id.is_empty() && !l.is_git_repo
            },
            || {
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(9.0))
                    .bg(t::warn().opacity(0.10))
                    .border(px(1.0))
                    .border_color(t::warn().opacity(0.32))
                    .test_id("non-git-checkpoint-notice")
                    .child(k::text_label(
                        "当前工作区不是 Git 仓库，已禁用每轮快照与工作区回退功能",
                        11.5,
                        t::warn(),
                    ))
                    .into_element()
            },
        ))
        .child(timeline_scroll(st.clone()))
        .child(steer_composer(st))
}

fn timeline_scroll(st: Store) -> View {
    let st_items = st.clone();
    let st_row = st.clone();
    let st_load_cond = st.clone();
    let st_err_cond = st.clone();
    let st_err_body = st.clone();
    let st_hint_cond = st.clone();
    let st_live = st.clone();
    let st_more_cond = st.clone();
    let st_more_btn = st.clone();
    let scroll_ref = element_ref();
    let scroll_ref_eff = scroll_ref;
    let last_state = stored((String::new(), 0_i64, 0_usize));
    let st_eff = st.clone();

    effect(move || {
        let tid = st_eff.nav.selected_id.get();
        let items = st_eff.mission.timeline.get();
        let n = items.len();
        let tail_seq = items.last().map(|it| it.seq).unwrap_or(0);
        let should_scroll = last_state.with(|cur| {
            let changed = workstation_desktop_core::should_auto_scroll_timeline(
                &cur.0, cur.1, cur.2, &tid, tail_seq, n,
            );
            *cur = (tid.clone(), tail_seq, n);
            changed
        });
        if should_scroll && n > 0 && st_eff.mission.highlighted_event_seq.get_untracked() == 0 {
            scroll_ref_eff.scroll_to_end(true);
        }
    });

    view()
        .flex_1()
        .h_full()
        .w_full()
        .overflow_hidden()
        .child(
            scroll()
                .element_ref(&scroll_ref)
                .w_full()
                .h_full()
                .child(
                    view()
                        .flex_col()
                        .gap(px(10.0))
                        .px(px(2.0))
                        .py(px(2.0))
                        .child(when(
                            {
                                let st_hl_c = st.clone();
                                move || st_hl_c.mission.highlighted_event_seq.get() > 0
                            },
                            {
                                let st_hl_b = st.clone();
                                move || {
                                    let st_hl_lbl = st_hl_b.clone();
                                    let st_hl_clear = st_hl_b.clone();
                                    view()
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(10.0))
                                        .px(px(12.0))
                                        .py(px(8.0))
                                        .rounded(px(10.0))
                                        .bg(t::accent().opacity(0.12))
                                        .border(px(1.0))
                                        .border_color(t::accent().opacity(0.4))
                                        .test_id("timeline-jump-banner")
                                        .child(
                                            text(move || {
                                                let sq =
                                                    st_hl_lbl.mission.highlighted_event_seq.get();
                                                k::sh(format!(
                                                    "已定位到搜索匹配事件 #{sq} 附近上下文"
                                                ))
                                            })
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t::accent_soft()),
                                        )
                                        .child(k::btn_small(
                                            "返回最新",
                                            k::BtnKind::Secondary,
                                            "btn-timeline-jump-latest",
                                            move || {
                                                let tid = st_hl_clear.nav.selected_id.get();
                                                if !tid.is_empty() {
                                                    st_hl_clear.select_task(&tid);
                                                }
                                            },
                                        ))
                                        .into_element()
                                }
                            },
                        ))
                        .child(when(
                            move || st_more_cond.mission.timeline_has_more.get(),
                            move || {
                                let st_load = st_more_btn.clone();
                                let st_lbl = st_more_btn.clone();
                                view()
                                    .w_full()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .px(px(12.0))
                                    .py(px(8.0))
                                    .rounded(px(10.0))
                                    .bg(t::sub_card())
                                    .border(px(1.0))
                                    .border_color(t::border())
                                    .test_id("timeline-truncation-banner")
                                    .child(k::text_label(
                                        "当前仅展示最近事件，还有更早的执行历史未加载",
                                        11.5,
                                        t::text_sec(),
                                    ))
                                    .child(
                                        k::interactive_row("btn-load-older-timeline", move || {
                                            st_load.load_older_timeline();
                                        })
                                        .px(px(10.0))
                                        .py(px(4.5))
                                        .rounded(px(7.0))
                                        .bg(t::btn_sec())
                                        .border(px(1.0))
                                        .border_color(t::border())
                                        .hover(|s| s.bg(t::btn_sec_hover()))
                                        .child(
                                            text(move || {
                                                if st_lbl.mission.timeline_loading_older.get() {
                                                    k::sh("正在加载更早事件…")
                                                } else {
                                                    k::sh("加载更早事件")
                                                }
                                            })
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t::text()),
                                        ),
                                    )
                                    .into_element()
                            },
                        ))
                        .child(each(
                            move || st_items.mission.timeline.get().as_ref().clone(),
                            |it: &Arc<TimelineItem>| format!("{}-{}", it.seq, it.ts),
                            move |item: ReadSignal<Arc<TimelineItem>>, _idx: ReadSignal<usize>| -> AnyElement {
                                timeline_row(st_row.clone(), item).into_element()
                            },
                        ))
                        .child(live_stream_bubble(st_live))
                        .child(when(
                            move || {
                                st_load_cond.mission.timeline_state.get().is_loading()
                                    && st_load_cond.mission.timeline.get().is_empty()
                                    && st_load_cond.mission.stream_text.get().is_empty()
                                    && st_load_cond.mission.stream_thought.get().is_empty()
                            },
                            || {
                                k::loading_state("正在加载执行时间线…", "timeline-loading-state")
                                    .into_element()
                            },
                        ))
                        .child(when(
                            move || {
                                st_err_cond.mission.timeline_state.get().is_error()
                                    && st_err_cond.mission.timeline.get().is_empty()
                            },
                            move || {
                                let msg = st_err_body
                                    .mission
                                    .timeline_state
                                    .get()
                                    .error_message()
                                    .unwrap_or("加载失败")
                                    .to_string();
                                let st_retry = st_err_body.clone();
                                k::error_state(
                                    "加载执行时间线失败",
                                    msg,
                                    "重试",
                                    "btn-timeline-retry",
                                    move || st_retry.load_timeline(),
                                )
                                .into_element()
                            },
                        ))
                        .child(when(
                            move || {
                                !st_hint_cond.mission.timeline_state.get().is_loading()
                                    && !st_hint_cond.mission.timeline_state.get().is_error()
                                    && st_hint_cond.mission.timeline.get().is_empty()
                                    && st_hint_cond.mission.stream_text.get().is_empty()
                                    && st_hint_cond.mission.stream_thought.get().is_empty()
                            },
                            move || {
                                view()
                                    .py(px(30.0))
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(k::brand_tile(44.0))
                                    .child(k::text_label("Super-agent 尚未产生执行事件", 13.0, t::text_sec()))
                                    .child(k::text_label("发起任务后，Agent 输出、工具调用、独立验收与自修复过程会实时呈现在这里", 11.5, t::text_muted()))
                                    .into_element()
                            },
                        )),
                ),
        )
}

fn live_stream_bubble(st: Store) -> AnyElement {
    let st_cond = st.clone();
    when(
        move || {
            !st_cond.mission.stream_text.get().is_empty()
                || !st_cond.mission.stream_thought.get().is_empty()
        },
        move || {
            let st_th_cond = st.clone();
            let st_th_body = st.clone();
            let st_txt_cond = st.clone();
            let st_md = st.clone();
            view()
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .p(px(4.0))
                .child(when(
                    move || !st_th_cond.mission.stream_thought.get().is_empty(),
                    move || {
                        let thought_expanded = signal(false);
                        let st_th_txt = st_th_body.clone();
                        k::flat_card()
                            .w_full()
                            .overflow_hidden()
                            .bg(t::sub_card())
                            .border_color(t::hairline())
                            .child(
                                view()
                                    .flex_col()
                                    .child(
                                        k::interactive_row(
                                            "live-thought-drawer-toggle",
                                            move || {
                                                let e = !thought_expanded.get();
                                                thought_expanded.set(e);
                                            },
                                        )
                                        .w_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .px(px(12.0))
                                        .py(px(7.0))
                                        .expanded(move || Some(thought_expanded.get()))
                                        .hover(|s| s.bg(t::hover_tint(0.025)))
                                        .child(
                                            text(move || {
                                                if thought_expanded.get() { "▾" } else { "▸" }
                                            })
                                            .text_size(px(11.5))
                                            .text_color(t::text_muted())
                                            .w(px(12.0)),
                                        )
                                        .child(
                                            view()
                                                .size(px(6.5))
                                                .rounded_full()
                                                .bg(t::accent())
                                                .animate_pulse(),
                                        )
                                        .child(k::text_label("思考过程", 11.5, t::text_sec()))
                                        .child(
                                            text(move || {
                                                if thought_expanded.get() {
                                                    "点击收起"
                                                } else {
                                                    "点击展开"
                                                }
                                            })
                                            .text_size(px(10.5))
                                            .text_color(t::text_muted()),
                                        ),
                                    )
                                    .child(when(
                                        move || thought_expanded.get(),
                                        move || {
                                            let st_inner = st_th_txt.clone();
                                            k::well()
                                                .mx(px(12.0))
                                                .mb(px(10.0))
                                                .p(px(10.0))
                                                .child(
                                                    scroll().max_h(px(220.0)).w_full().child(
                                                        text(move || {
                                                            k::sh(
                                                                st_inner
                                                                    .mission
                                                                    .stream_thought
                                                                    .get(),
                                                            )
                                                        })
                                                        .text_size(px(11.5))
                                                        .font_family("SF Mono, Menlo, monospace")
                                                        .text_color(t::text_sec())
                                                        .select_text(),
                                                    ),
                                                )
                                                .into_element()
                                        },
                                    )),
                            )
                            .into_element()
                    },
                ))
                .child(when(
                    move || !st_txt_cond.mission.stream_text.get().is_empty(),
                    move || {
                        let st_md_inner = st_md.clone();
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        view()
                                            .size(px(7.0))
                                            .rounded_full()
                                            .bg(t::accent())
                                            .animate_pulse(),
                                    )
                                    .child(k::text_label(
                                        "Agent 正在输出…",
                                        11.5,
                                        t::accent_soft(),
                                    )),
                            )
                            .child(
                                text_view()
                                    .w_full()
                                    .markdown(move || {
                                        k::some_sh(st_md_inner.mission.stream_text.get())
                                    })
                                    .options(streaming_md_opts()),
                            )
                            .into_element()
                    },
                ))
                .into_element()
        },
    )
    .into_element()
}

fn streaming_md_opts() -> MarkdownOptions {
    MarkdownOptions {
        streaming: true,
        math: false,
        ..Default::default()
    }
}

fn static_md_opts() -> MarkdownOptions {
    MarkdownOptions {
        streaming: false,
        math: false,
        ..Default::default()
    }
}

fn resolve_checkpoint(st: &Store, it: &TimelineItem) -> Option<crate::types::Checkpoint> {
    st.checkpoint_by_id(&it.checkpoint_id).or_else(|| {
        if it.checkpoint_id.is_empty() {
            None
        } else {
            Some(crate::types::Checkpoint {
                id: it.checkpoint_id.clone(),
                task_id: st.nav.selected_id.get(),
                run_id: String::new(),
                attempt: it.attempt,
                tree_oid: String::new(),
                tree_hash: it.tree_hash.clone(),
                ref_name: String::new(),
                created_at: it.ts,
            })
        }
    })
}

fn timeline_row(st: Store, item: ReadSignal<Arc<TimelineItem>>) -> AnyElement {
    let m = motion().entering(MotionPreset::FadeInUp);
    let init_item = item.get();

    match init_item.kind.as_str() {
        "user" => view()
            .w_full()
            .flex_row()
            .justify_end()
            .bind_motion(&m)
            .child(
                view()
                    .max_w(px(680.0))
                    .bg(t::accent_tint(0.12))
                    .border(px(1.0))
                    .border_color(t::accent().opacity(0.24))
                    .rounded(px(14.0))
                    .border_curve(BorderCurve::Continuous)
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        text(move || k::sh(item.get().title.as_str()))
                            .text_size(px(11.0))
                            .text_color(t::accent_soft())
                            .line_height(px(11.0 * 1.38)),
                    )
                    .child(
                        text(move || k::sh(item.get().text.as_str()))
                            .text_size(px(13.0))
                            .line_height(px(20.0))
                            .text_color(t::text())
                            .select_text(),
                    ),
            )
            .into_element(),
        "agent" => {
            let st_copy = st.clone();
            let copy_tid = format!("btn-agent-copy-{}", init_item.seq);
            view()
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .py(px(4.0))
                .bind_motion(&m)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(7.0))
                                .child(k::brand_tile(19.0))
                                .child(k::text_label("Agent", 11.5, t::accent_soft())),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(k::btn_small(
                                    "复制",
                                    k::BtnKind::Ghost,
                                    &copy_tid,
                                    move || {
                                        let txt = item.get().text.clone();
                                        spawn(async move {
                                            let _ = set_clipboard_text(txt).await;
                                        });
                                        st_copy.set_notice("已复制 Agent 回复到剪贴板", "ok");
                                    },
                                ))
                                .child(
                                    text(move || {
                                        k::sh(crate::timeline::format_time_hms(item.get().ts))
                                    })
                                    .text_size(px(10.5))
                                    .text_color(t::text_muted())
                                    .font_family("SF Mono, Menlo, monospace"),
                                ),
                        ),
                )
                .child(
                    text_view()
                        .w_full()
                        .markdown(move || k::some_sh(item.get().text.as_str()))
                        .options(static_md_opts()),
                )
                .into_element()
        }
        "tool" | "tool_err" => tool_card(st, item, m).into_element(),
        "checkpoint" => {
            let cp_id_for_tid = init_item.checkpoint_id.clone();
            let st_can = st.clone();
            let st_click = st.clone();
            let st_no_git = st.clone();
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .bg(t::sub_card())
                .border(px(1.0))
                .border_color(t::accent().opacity(0.24))
                .bind_motion(&m)
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_1()
                        .child(k::pill_dynamic(
                            move || k::sh(format!("Turn {}", item.get().attempt)),
                            || "accent",
                        ))
                        .child(
                            text(move || k::sh(item.get().title.as_str()))
                                .text_size(px(12.0))
                                .text_color(t::text()),
                        )
                        .child(
                            text(move || k::sh(item.get().text.as_str()))
                                .text_size(px(10.5))
                                .text_color(t::text_muted())
                                .font_family("SF Mono, Menlo, monospace"),
                        ),
                )
                .child(when(
                    move || {
                        let it = item.get();
                        st_can.mission.ledger.get().is_git_repo
                            && resolve_checkpoint(&st_can, &it).is_some()
                    },
                    move || {
                        let st_fk = st_click.clone();
                        let st_rw = st_click.clone();
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(k::btn_small(
                                "从快照分叉",
                                k::BtnKind::Secondary,
                                &format!("btn-timeline-fork-{cp_id_for_tid}"),
                                move || {
                                    let cur = item.get();
                                    if let Some(cp) = resolve_checkpoint(&st_fk, &cur) {
                                        st_fk.request_fork(cp);
                                    }
                                },
                            ))
                            .child(k::btn_small(
                                "回退到此快照",
                                k::BtnKind::Secondary,
                                &format!("btn-timeline-rewind-{cp_id_for_tid}"),
                                move || {
                                    let cur = item.get();
                                    if let Some(cp) = resolve_checkpoint(&st_rw, &cur) {
                                        st_rw.request_rewind(cp);
                                    }
                                },
                            ))
                            .into_element()
                    },
                ))
                .child(when(
                    move || {
                        let it = item.get();
                        !(st_no_git.mission.ledger.get().is_git_repo
                            && resolve_checkpoint(&st_no_git, &it).is_some())
                    },
                    move || {
                        k::text_label("非 Git 工作区（已禁用）", 10.5, t::text_muted())
                            .into_element()
                    },
                ))
                .into_element()
        }
        "verify" | "done" | "error" | "gate" | "rewind" => {
            let tone_of = |it: &TimelineItem| -> String {
                if it.kind == "gate" {
                    "warn".to_string()
                } else {
                    it.tone.clone()
                }
            };
            view()
                .w_full()
                .flex_row()
                .items_start()
                .gap(px(11.0))
                .p(px(11.0))
                .rounded(px(10.0))
                .bg(move || t::tone_color(&tone_of(&item.get())).opacity(0.06))
                .border(px(1.0))
                .border_color(move || t::tone_color(&tone_of(&item.get())).opacity(0.20))
                .bind_motion(&m)
                .child(
                    view()
                        .w(px(22.0))
                        .h(px(22.0))
                        .rounded_full()
                        .bg(move || t::tone_color(&tone_of(&item.get())).opacity(0.16))
                        .items_center()
                        .justify_center()
                        .flex_none()
                        .child(
                            text(move || {
                                let it = item.get();
                                let tone = tone_of(&it);
                                k::sh(workstation_desktop_core::timeline_event_glyph(
                                    &it.kind, &tone,
                                ))
                            })
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(move || t::tone_color(&tone_of(&item.get()))),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            text(move || k::sh(item.get().title.as_str()))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || t::tone_color(&tone_of(&item.get()))),
                        )
                        .child(when(
                            move || !item.get().text.is_empty(),
                            move || {
                                text(move || k::sh(item.get().text.as_str()))
                                    .text_size(px(12.0))
                                    .line_height(px(18.0))
                                    .text_color(t::text_sec())
                                    .select_text()
                                    .into_element()
                            },
                        )),
                )
                .into_element()
        }
        _ => view().into_element(),
    }
}

fn tool_card(st: Store, item: ReadSignal<Arc<TimelineItem>>, m: Motion) -> View {
    let init = item.get();
    let init_badge = workstation_desktop_core::derive_tool_status_badge(&init.state, &init.kind);
    let expanded = signal(init_badge.is_running || init_badge.is_failed);
    let toggle_tid = format!("tool-card-toggle-{}", init.seq);
    let copy_output_tid = format!("btn-tool-copy-output-{}", init.seq);

    k::flat_card()
        .w_full()
        .overflow_hidden()
        .bg(t::sub_card())
        .border_color(move || {
            let it = item.get();
            if workstation_desktop_core::derive_tool_status_badge(&it.state, &it.kind).is_failed {
                t::bad().opacity(0.35)
            } else {
                t::hairline()
            }
        })
        .bind_motion(&m)
        .child(
            view()
                .flex_col()
                .child(
                    k::interactive_row(&toggle_tid, move || {
                        let e = !expanded.get();
                        expanded.set(e);
                    })
                    .w_full()
                    .flex_row()
                    .items_center()
                    .gap(px(9.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .expanded(move || Some(expanded.get()))
                    .hover(|s| s.bg(t::hover_tint(0.025)))
                    .child(
                        text(move || if expanded.get() { "▾" } else { "▸" })
                            .text_size(px(11.5))
                            .text_color(t::text_muted())
                            .w(px(12.0)),
                    )
                    .child(tool_state_dot(item))
                    .child(
                        text(move || k::sh(item.get().title.as_str()))
                            .text_size(px(12.0))
                            .font_family("SF Mono, Menlo, monospace")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t::text())
                            .flex_none(),
                    )
                    .child(
                        text(move || {
                            let it = item.get();
                            let summary = it
                                .text
                                .lines()
                                .next()
                                .filter(|s| !s.is_empty())
                                .or_else(|| it.output.lines().next())
                                .unwrap_or("");
                            k::sh(crate::timeline::truncate_chars(summary, 100))
                        })
                        .text_size(px(11.5))
                        .font_family("SF Mono, Menlo, monospace")
                        .text_color(t::text_muted())
                        .number_of_lines(1)
                        .flex_1(),
                    )
                    .child(k::pill_dynamic(
                        move || {
                            let it = item.get();
                            k::sh(
                                workstation_desktop_core::derive_tool_status_badge(
                                    &it.state, &it.kind,
                                )
                                .label,
                            )
                        },
                        move || {
                            let it = item.get();
                            workstation_desktop_core::derive_tool_status_badge(&it.state, &it.kind)
                                .tone
                        },
                    )),
                )
                .child(when(
                    move || expanded.get(),
                    move || {
                        let st_copy = st.clone();
                        let copy_tid = copy_output_tid.clone();
                        view()
                            .flex_col()
                            .gap(px(8.0))
                            .mx(px(12.0))
                            .mb(px(10.0))
                            .child(when(
                                move || !item.get().text.is_empty(),
                                move || {
                                    view()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(k::text_label("输入参数", 10.5, t::text_muted()))
                                        .child(
                                            k::well().p(px(10.0)).child(
                                                text(move || k::sh(item.get().text.as_str()))
                                                    .text_size(px(11.5))
                                                    .font_family("SF Mono, Menlo, monospace")
                                                    .text_color(t::text_sec())
                                                    .select_text(),
                                            ),
                                        )
                                        .into_element()
                                },
                            ))
                            .child(when(
                                move || !item.get().output.is_empty(),
                                move || {
                                    let st_btn = st_copy.clone();
                                    let btn_tid = copy_tid.clone();
                                    view()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    text(move || {
                                                        let it = item.get();
                                                        if workstation_desktop_core::derive_tool_status_badge(
                                                            &it.state,
                                                            &it.kind,
                                                        )
                                                        .is_failed
                                                        {
                                                            "错误输出"
                                                        } else {
                                                            "输出结果"
                                                        }
                                                    })
                                                    .text_size(px(10.5))
                                                    .text_color(t::text_muted()),
                                                )
                                                .child(k::btn_small(
                                                    "复制输出",
                                                    k::BtnKind::Ghost,
                                                    &btn_tid,
                                                    move || {
                                                        let out_txt = item.get().output.clone();
                                                        spawn(async move {
                                                            let _ = set_clipboard_text(out_txt).await;
                                                        });
                                                        st_btn.set_notice(
                                                            "已复制工具输出到剪贴板",
                                                            "ok",
                                                        );
                                                    },
                                                )),
                                        )
                                        .child(
                                            k::well().p(px(10.0)).child(
                                                scroll().max_h(px(240.0)).w_full().child(
                                                    text(move || k::sh(item.get().output.as_str()))
                                                        .text_size(px(11.5))
                                                        .font_family("SF Mono, Menlo, monospace")
                                                        .text_color(t::text_sec())
                                                        .select_text(),
                                                ),
                                            ),
                                        )
                                        .into_element()
                                },
                            ))
                            .into_element()
                    },
                )),
        )
}

fn tool_state_dot(item: ReadSignal<Arc<TimelineItem>>) -> View {
    view()
        .size(px(7.0))
        .flex_none()
        .items_center()
        .justify_center()
        .child(when(
            move || {
                let it = item.get();
                let b = workstation_desktop_core::derive_tool_status_badge(&it.state, &it.kind);
                b.is_running && !b.is_failed
            },
            || {
                view()
                    .size(px(7.0))
                    .rounded_full()
                    .bg(t::accent())
                    .animate_pulse()
                    .into_element()
            },
        ))
        .child(when(
            move || {
                let it = item.get();
                let b = workstation_desktop_core::derive_tool_status_badge(&it.state, &it.kind);
                !b.is_running || b.is_failed
            },
            move || {
                view()
                    .size(px(7.0))
                    .rounded_full()
                    .bg(move || {
                        let it = item.get();
                        if workstation_desktop_core::derive_tool_status_badge(&it.state, &it.kind)
                            .is_failed
                        {
                            t::bad()
                        } else {
                            t::ok()
                        }
                    })
                    .into_element()
            },
        ))
}

fn gate_strip(st: Store) -> AnyElement {
    let st_cond = st.clone();
    when(
        move || {
            let l = st_cond.mission.ledger.get();
            !l.open_gates.is_empty() || !l.child_open_gates.is_empty()
        },
        move || {
            let st_items = st.clone();
            let st_rows = st.clone();
            let st_child_cond = st.clone();
            let st_child_items = st.clone();
            let st_child_rows = st.clone();
            view()
                .px(px(20.0))
                .pt(px(10.0))
                .flex_col()
                .gap(px(8.0))
                .child(each(
                    move || st_items.mission.ledger.get().open_gates.clone(),
                    |g: &GateRecord| g.id.clone(),
                    move |g: ReadSignal<GateRecord>, _| -> AnyElement {
                        gate_card(st_rows.clone(), g).into_element()
                    },
                ))
                .child(when(
                    move || {
                        !st_child_cond
                            .mission
                            .ledger
                            .get()
                            .child_open_gates
                            .is_empty()
                    },
                    move || {
                        let st_ci = st_child_items.clone();
                        let st_cr = st_child_rows.clone();
                        view()
                            .flex_col()
                            .gap(px(8.0))
                            .pt(px(4.0))
                            .child(
                                k::text_label(
                                    "子任务门禁 · 可直接在此裁决，无需进入子任务",
                                    11.5,
                                    t::warn(),
                                )
                                .test_id("child-gates-banner"),
                            )
                            .child(each(
                                move || st_ci.mission.ledger.get().child_open_gates.clone(),
                                |g: &GateRecord| g.id.clone(),
                                move |g: ReadSignal<GateRecord>, _| -> AnyElement {
                                    gate_card(st_cr.clone(), g).into_element()
                                },
                            ))
                            .into_element()
                    },
                ))
        },
    )
    .into_element()
}

pub fn gate_card(st: Store, gate: ReadSignal<GateRecord>) -> View {
    let m = motion().entering(MotionPreset::FadeInDown);
    let st_badge = st.clone();
    let st_note = st.clone();
    let st_err_c = st.clone();
    let st_err_b = st.clone();
    let st_btns = st.clone();
    let st_for_more = st.clone();

    let tech_open = signal(false);
    let more_open = signal(false);

    let g_init = gate.get();
    let gid_init = g_init.id;
    let _ = st.gate_note_signal_with_prefill(
        &gid_init,
        if g_init.is_secret == Some(true) {
            None
        } else {
            g_init.prefill.as_deref()
        },
    );
    let gid_for_tech_tid = gid_init.clone();
    let gid_for_tech_panel = gid_init.clone();
    let gid_for_more_tid = gid_init.clone();
    let gid_for_more_menu = gid_init;

    card()
        .w_full()
        .bg(t::gate_card_bg())
        .border_color(t::warn().opacity(0.36))
        .p(px(14.0))
        .flex_col()
        .gap(px(10.0))
        .bind_motion(&m)
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(k::pill_dynamic(
                            move || k::sh(crate::ui_copy::risk_class_label(&gate.get().risk_class)),
                            move || crate::ui_copy::risk_class_tone(&gate.get().risk_class),
                        ))
                        .child(
                            text(move || {
                                let t = gate.get().title;
                                k::sh(if t.is_empty() {
                                    "门禁审批请求".to_string()
                                } else {
                                    t
                                })
                            })
                            .text_size(px(13.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(t::text()),
                        ),
                )
                .child(
                    k::interactive_row(
                        &format!("gate-{gid_for_tech_tid}-tech-toggle"),
                        move || {
                            tech_open.set(!tech_open.get());
                        },
                    )
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .expanded(move || Some(tech_open.get()))
                    .hover(|s| s.bg(t::hover_tint(0.05)))
                    .child(
                        text(move || {
                            if tech_open.get() {
                                "技术详情 ▾"
                            } else {
                                "技术详情 ▸"
                            }
                        })
                        .text_size(px(11.0))
                        .text_color(t::text_muted()),
                    ),
                ),
        )
        .child(when(
            move || {
                let g = gate.get();
                !crate::ui_copy::format_gate_summary(&g.summary, &g.risk_class).is_empty()
            },
            move || {
                text(move || {
                    let g = gate.get();
                    k::sh(crate::ui_copy::format_gate_summary(
                        &g.summary,
                        &g.risk_class,
                    ))
                })
                .text_size(px(12.2))
                .line_height(px(18.0))
                .text_color(t::text_sec())
                .select_text()
                .into_element()
            },
        ))
        .child(when(
            move || tech_open.get(),
            move || {
                k::well()
                    .w_full()
                    .px(px(11.0))
                    .py(px(8.0))
                    .flex_col()
                    .gap(px(4.0))
                    .test_id(&format!("gate-{gid_for_tech_panel}-tech-panel"))
                    .child(
                        text(move || k::sh(format!("修订版本：rev {}", gate.get().revision)))
                            .text_size(px(10.8))
                            .font_family("SF Mono, Menlo, monospace")
                            .text_color(t::text_muted())
                            .select_text(),
                    )
                    .child(
                        text(move || {
                            k::sh(format!(
                                "操作摘要：{}",
                                workstation_desktop_core::short_digest(&gate.get().action_digest)
                            ))
                        })
                        .text_size(px(10.8))
                        .font_family("SF Mono, Menlo, monospace")
                        .text_color(t::text_muted())
                        .select_text(),
                    )
                    .child(
                        text(move || {
                            let g = gate.get();
                            k::sh(format!(
                                "门禁 ID：{} · 风险等级：{}",
                                g.id,
                                if g.risk_class.is_empty() {
                                    "default"
                                } else {
                                    g.risk_class.as_str()
                                }
                            ))
                        })
                        .text_size(px(10.5))
                        .font_family("SF Mono, Menlo, monospace")
                        .text_color(t::text_muted())
                        .select_text(),
                    )
                    .into_element()
            },
        ))
        .child(when(
            move || {
                matches!(
                    gate.get().kind.as_str(),
                    "input_request" | "verify_required"
                )
            },
            move || {
                let g = gate.get();
                let spec = workstation_desktop_core::derive_gate_input_spec(
                    &g.kind,
                    g.is_secret,
                    g.multiline,
                    g.prefill.as_deref(),
                );
                let prefill = if spec.use_prefill {
                    g.prefill.as_deref()
                } else {
                    None
                };
                let note_sig_field = st_note.gate_note_signal_with_prefill(&g.id, prefill);
                let is_secret = spec.is_secret;
                let should_focus = st_note.gates.focused_gate_id.get_untracked() == g.id;
                k::labeled_text_field_with(
                    spec.label,
                    note_sig_field,
                    spec.placeholder,
                    &format!("input-gate-note-{}", g.id),
                    spec.is_multiline,
                    spec.height,
                    move |i| {
                        let i = if is_secret { i.masked(true) } else { i };
                        if should_focus { i.auto_focus(true) } else { i }
                    },
                )
                .into_element()
            },
        ))
        .child(when(
            move || {
                let g = gate.get();
                st_err_c.gates.gate_input_error_id.get() == g.id
                    && !st_err_c.gates.gate_input_error.get().is_empty()
            },
            move || {
                let g = gate.get();
                let st_msg = st_err_b.clone();
                text(move || k::sh(st_msg.gates.gate_input_error.get()))
                    .test_id(&format!("gate-input-error-{}", g.id))
                    .text_size(px(11.5))
                    .text_color(t::bad())
                    .into_element()
            },
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(each(
                            move || {
                                let g = gate.get();
                                crate::ui_copy::partition_gate_choices(
                                    &g.risk_class,
                                    &g.choices,
                                    g.recommended.as_deref(),
                                )
                                .immediate
                            },
                            |act: &crate::ui_copy::GateChoiceAction| act.id.clone(),
                            move |act: ReadSignal<crate::ui_copy::GateChoiceAction>,
                                  _|
                                  -> AnyElement {
                                let a0 = act.get();
                                let g0 = gate.get();
                                let st_b = st_btns.clone();
                                let tid = format!("gate-{}-{}", g0.id, a0.id);
                                k::btn(a0.label, a0.kind, &tid, move || {
                                    let g = gate.get();
                                    let choice_id = act.get().id;
                                    if st_b.gates.busy_gate.get() == g.id {
                                        return;
                                    }
                                    let note = st_b.gate_note_signal(&g.id).get();
                                    st_b.resolve_gate_with_note(
                                        &g.id,
                                        &choice_id,
                                        &g.action_digest,
                                        g.revision,
                                        &note,
                                    );
                                })
                                .into_element()
                            },
                        ))
                        .child(k::live_status().child(when(
                            move || st_badge.gates.busy_gate.get() == gate.get().id,
                            || k::text_label("正在提交裁决…", 11.5, t::warn()).into_element(),
                        ))),
                )
                .child(when(
                    move || {
                        let g = gate.get();
                        !crate::ui_copy::partition_gate_choices(
                            &g.risk_class,
                            &g.choices,
                            g.recommended.as_deref(),
                        )
                        .disclosure
                        .is_empty()
                    },
                    move || {
                        k::interactive_row(
                            &format!("gate-{gid_for_more_tid}-more-options"),
                            move || {
                                more_open.set(!more_open.get());
                            },
                        )
                        .px(px(11.0))
                        .py(px(6.5))
                        .rounded(px(9.0))
                        .bg(t::btn_sec())
                        .border(px(1.0))
                        .border_color(t::border())
                        .expanded(move || Some(more_open.get()))
                        .hover(|s| s.bg(t::btn_sec_hover()))
                        .child(
                            text(move || {
                                if more_open.get() {
                                    "更多授权选项 ▴"
                                } else {
                                    "更多授权选项 ▾"
                                }
                            })
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t::text_sec()),
                        )
                        .into_element()
                    },
                )),
        )
        .child(when(
            move || {
                if !more_open.get() {
                    return false;
                }
                let g = gate.get();
                !crate::ui_copy::partition_gate_choices(
                    &g.risk_class,
                    &g.choices,
                    g.recommended.as_deref(),
                )
                .disclosure
                .is_empty()
            },
            move || {
                let st_m_outer = st_for_more.clone();
                k::well()
                    .w_full()
                    .p(px(8.0))
                    .flex_col()
                    .gap(px(6.0))
                    .test_id(&format!("gate-{gid_for_more_menu}-more-menu"))
                    .child(k::text_label(
                        "更宽泛的自动授权选项（请确认影响范围后选择）",
                        11.0,
                        t::text_muted(),
                    ))
                    .child(each(
                        move || {
                            let g = gate.get();
                            crate::ui_copy::partition_gate_choices(
                                &g.risk_class,
                                &g.choices,
                                g.recommended.as_deref(),
                            )
                            .disclosure
                        },
                        |act: &crate::ui_copy::GateChoiceAction| act.id.clone(),
                        move |act: ReadSignal<crate::ui_copy::GateChoiceAction>, _| -> AnyElement {
                            let a0 = act.get();
                            let g0 = gate.get();
                            let st_m = st_m_outer.clone();
                            let tid = format!("gate-{}-{}", g0.id, a0.id);
                            let hint = a0.scope_hint.unwrap_or("扩大当前门禁的自动授权范围");
                            let prefixes = a0.rule_prefixes.clone();
                            let prefix_tid = format!("gate-{}-{}-prefixes", g0.id, a0.id);
                            let mut info_col = view()
                                .flex_1()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    view()
                                        .flex_row()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(k::text_label(a0.label.clone(), 12.0, t::text())),
                                )
                                .child(k::text_label(hint, 10.8, t::text_muted()));
                            if !prefixes.is_empty() {
                                let preview_text = format!("将放行前缀：{}", prefixes.join(" · "));
                                info_col = info_col.child(
                                    view()
                                        .test_id(&prefix_tid)
                                        .self_start()
                                        .px(px(8.0))
                                        .py(px(2.5))
                                        .rounded(px(6.0))
                                        .bg(t::warn().opacity(0.14))
                                        .border(px(1.0))
                                        .border_color(t::warn().opacity(0.35))
                                        .child(
                                            text(preview_text)
                                                .text_size(px(11.0))
                                                .font_family("SF Mono, Menlo, monospace")
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(t::warn()),
                                        ),
                                );
                            }
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(px(8.0))
                                .bg(t::card())
                                .border(px(1.0))
                                .border_color(t::hairline())
                                .child(info_col)
                                .child(k::btn_small(a0.label, a0.kind, &tid, move || {
                                    let g = gate.get();
                                    let choice_id = act.get().id;
                                    if st_m.gates.busy_gate.get() == g.id {
                                        return;
                                    }
                                    more_open.set(false);
                                    let note = st_m.gate_note_signal(&g.id).get();
                                    st_m.resolve_gate_with_note(
                                        &g.id,
                                        &choice_id,
                                        &g.action_digest,
                                        g.revision,
                                        &note,
                                    );
                                }))
                                .into_element()
                        },
                    ))
                    .into_element()
            },
        ))
}

fn steer_composer(st: Store) -> View {
    use workstation_desktop_core::ComposerTarget;
    let st_send = st.clone();
    let st_m = st.clone();
    let st_s = st.clone();
    let st_i = st.clone();
    let st_chips = st.clone();
    let st_picker = st.clone();
    let st_bar = st.clone();

    card()
        .w_full()
        .p(px(11.0))
        .bg(t::modal_bg())
        .border_color(t::modal_border())
        .rounded(px(14.0))
        .shadow_lg()
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(k::text_label("插话纠偏 / 追加需求", 11.5, t::text_sec()))
                        .child(k::select_pills(
                            &[("auto", "自动"), ("steer", "引导"), ("interrupt", "打断")],
                            st.mission.steer_mode,
                            move |v| st_m.set_steer_mode(v),
                            "steer-mode-",
                        )),
                )
                .child(
                    text(move || {
                        let l = st_s.mission.ledger.get();
                        let q = &l.steer_queue;
                        k::sh(workstation_desktop_core::format_steer_queue_status(
                            q.turn_in_flight,
                            q.queued_count,
                        ))
                    })
                    .text_size(px(10.5))
                    .font_family("SF Mono, Menlo, monospace")
                    .text_color(t::text_muted()),
                ),
        )
        .child(super::attachments::composer_attachment_chips(
            st_chips,
            ComposerTarget::Steer,
        ))
        .child(super::attachments::composer_mention_picker(
            st_picker,
            ComposerTarget::Steer,
        ))
        .child({
            let st_slash_cond = st.clone();
            let st_slash_list = st.clone();
            let st_slash_insert = st.clone();
            let st_slash_run = st.clone();
            when(
                move || {
                    let input = st_slash_cond.mission.steer_text.get();
                    if !workstation_desktop_core::is_slash_command_input(&input) {
                        return false;
                    }
                    let cmds = st_slash_cond.mission.task_commands.get();
                    !workstation_desktop_core::filter_slash_commands(&cmds, &input).is_empty()
                },
                move || {
                    let sl = st_slash_list.clone();
                    let si = st_slash_insert.clone();
                    let sr = st_slash_run.clone();
                    k::well()
                        .w_full()
                        .p(px(8.0))
                        .flex_col()
                        .gap(px(4.0))
                        .test_id("slash-command-picker")
                        .child(k::text_label(
                            "Slash 命令（点击填充或直接执行）",
                            10.6,
                            t::text_muted(),
                        ))
                        .child(each(
                            move || {
                                let input = sl.mission.steer_text.get();
                                let cmds = sl.mission.task_commands.get();
                                workstation_desktop_core::filter_slash_commands(&cmds, &input)
                                    .into_iter()
                                    .take(8)
                                    .cloned()
                                    .collect::<Vec<_>>()
                            },
                            |c: &workstation_desktop_core::SlashCommandMeta| c.command.clone(),
                            move |item: ReadSignal<workstation_desktop_core::SlashCommandMeta>,
                                  _|
                                  -> AnyElement {
                                let cmd = item.get();
                                let cmd_ins = cmd.clone();
                                let cmd_run = cmd.clone();
                                let s_ins = si.clone();
                                let s_run = sr.clone();
                                let badge = if cmd.source == "workspace" {
                                    "工作区"
                                } else {
                                    "内置"
                                };
                                let row_tid = format!("slash-cmd-{}", cmd.name);
                                let run_tid = format!("btn-run-slash-{}", cmd.name);
                                let ins_tid = format!("btn-insert-slash-{}", cmd.name);
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .rounded(px(6.0))
                                    .bg(t::border().opacity(0.16))
                                    .test_id(&row_tid)
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .child(
                                                text(cmd.command.clone())
                                                    .text_size(px(12.0))
                                                    .font_family("SF Mono, Menlo, monospace")
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t::accent()),
                                            )
                                            .child(k::text_label(badge, 10.2, t::text_muted()))
                                            .child(
                                                text(cmd.description.clone())
                                                    .text_size(px(11.3))
                                                    .text_color(t::text_sec())
                                                    .flex_1(),
                                            ),
                                    )
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(k::btn_small(
                                                "填充",
                                                k::BtnKind::Ghost,
                                                &ins_tid,
                                                move || s_ins.select_slash_command(&cmd_ins, false),
                                            ))
                                            .child(k::btn_small(
                                                "执行",
                                                k::BtnKind::Secondary,
                                                &run_tid,
                                                move || s_run.select_slash_command(&cmd_run, true),
                                            )),
                                    )
                                    .into_element()
                            },
                        ))
                        .into_element()
                },
            )
        })
        .child(
            view()
                .flex_row()
                .items_end()
                .gap(px(8.0))
                .child(view().flex_1().child(k::labeled_text_field(
                    "补充指令或纠偏内容",
                    st_i.mission.steer_text,
                    crate::ui_copy::STEER_INPUT_PLACEHOLDER,
                    "input-steer",
                    true,
                    52.0,
                )))
                .child(k::btn(
                    "发送指令",
                    k::BtnKind::Primary,
                    "btn-send-steer",
                    move || {
                        st_send.submit_steer();
                    },
                )),
        )
        .child(super::attachments::composer_attachment_toolbar(
            st_bar,
            ComposerTarget::Steer,
        ))
}

pub(crate) fn format_workspace_header_meta(l: &crate::types::Mission) -> String {
    let tsk = &l.task;
    let spent = l.budget.spent_usd.max(tsk.spent_usd);
    let cost_known = l.budget.cost_known || spent > 0.0;
    workstation_desktop_core::format_task_header_usage_meta(
        l.budget.attempt.max(tsk.attempt),
        l.budget.max_attempts.max(tsk.max_attempts),
        spent,
        l.budget.budget_usd.or(tsk.budget_usd),
        cost_known,
        l.budget.total_tokens,
        &tsk.isolation_mode,
        l.steer_queue.queued_count,
    )
}

pub(crate) fn workspace_context_meter(
    l: &crate::types::Mission,
) -> Option<workstation_desktop_core::ContextMeterDisplay> {
    workstation_desktop_core::format_context_meter(l.budget.context_used, l.budget.context_size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Budget, Mission};

    #[test]
    fn workspace_header_meta_and_context_meter_format_known_and_unknown_cost() {
        let mut mission = Mission::default();
        mission.task.isolation_mode = "worktree".into();
        mission.budget = Budget {
            budget_usd: Some(5.0),
            spent_usd: 0.245,
            attempt: 2,
            max_attempts: 4,
            total_tokens: 18_400,
            cost_known: true,
            context_used: Some(168_000),
            context_size: Some(200_000),
        };
        mission.steer_queue.queued_count = 1;

        assert_eq!(
            format_workspace_header_meta(&mission),
            "尝试 2/4 · $0.245 / $5.00 · 18.4k tok · 隔离 worktree · 队列 1"
        );
        let meter = workspace_context_meter(&mission).expect("context meter present");
        assert_eq!(meter.label, "上下文 168.0k / 200.0k (84%)");
        assert_eq!(meter.percent, 84);
        assert!(meter.is_warning);

        mission.budget.spent_usd = 0.0;
        mission.budget.cost_known = false;
        mission.budget.budget_usd = None;
        mission.budget.context_used = Some(40_000);
        assert_eq!(
            format_workspace_header_meta(&mission),
            "尝试 2/4 · N/A · 18.4k tok · 隔离 worktree · 队列 1"
        );
        let meter_ok = workspace_context_meter(&mission).expect("context meter present");
        assert_eq!(meter_ok.percent, 20);
        assert!(!meter_ok.is_warning);
    }
}
