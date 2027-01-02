use super::pipeline::pipeline_rail;
use crate::state::Store;
use crate::theme as t;
use crate::ui_kit as k;
use nsh_core::prelude::*;

fn display_title(st: &Store) -> String {
    let l = st.ledger().get();
    if !l.task.title.is_empty() {
        return l.task.title.clone();
    }
    let sel = st.selected_id().get();
    st.overview()
        .get()
        .missions
        .iter()
        .find(|m| m.id == sel)
        .map(|m| m.title.clone())
        .unwrap_or_else(|| "选择或新建一个任务".to_string())
}

fn current_task_driver(st: &Store) -> String {
    let sel = st.selected_id().get();
    let l = st.ledger().get();
    if l.task.id == sel && !l.task.driver_kind.is_empty() {
        return l.task.driver_kind.clone();
    }
    st.overview()
        .get()
        .missions
        .iter()
        .find(|m| m.id == sel)
        .map(|m| m.driver_kind.clone())
        .unwrap_or_default()
}

pub(crate) fn current_task_lifecycle_state(st: &Store) -> (String, bool, bool) {
    let sel = st.selected_id().get();
    let l = st.ledger().get();
    if l.task.id == sel && !l.task.status.is_empty() {
        return (
            l.task.status.clone(),
            l.task.archived_at.is_some(),
            l.steer_queue.turn_in_flight,
        );
    }
    let ov = st.overview().get();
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

pub(super) fn workspace_header(st: Store) -> View {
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
                                    let sel = st_spill.selected_id().get();
                                    st_spill
                                        .overview()
                                        .get()
                                        .missions
                                        .iter()
                                        .find(|m| m.id == sel)
                                        .map(|m| m.status.clone())
                                        .unwrap_or_else(|| {
                                            st_spill.ledger().get().task.status.clone()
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
                                                let l = st_mpill.ledger().get();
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
                                    st.workspace_path_menu_open(),
                                    move || st_path_toggle.toggle_workspace_path_menu(),
                                    move || st_path_target.active_workspace_path(),
                                    "workspace-",
                                    52,
                                ))
                                .child(
                                    text(move || {
                                        let l = st_meta.ledger().get();
                                        k::sh(format_workspace_header_meta(&l))
                                    })
                                    .text_size(px(11.0))
                                    .font_family("SF Mono, Menlo, monospace")
                                    .text_color(t::text_sec())
                                    .number_of_lines(1),
                                )
                                .child(when(
                                    move || {
                                        workspace_context_meter(&st_ctx_cond.ledger().get())
                                            .is_some()
                                    },
                                    move || {
                                        let st_t = st_ctx_txt.clone();
                                        let st_c = st_ctx_col.clone();
                                        text(move || {
                                            k::sh(
                                                workspace_context_meter(&st_t.ledger().get())
                                                    .map(|m| m.label)
                                                    .unwrap_or_default(),
                                            )
                                        })
                                        .text_size(px(11.0))
                                        .font_family("SF Mono, Menlo, monospace")
                                        .text_color(move || {
                                            if workspace_context_meter(&st_c.ledger().get())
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
                                            let l = sc.ledger().get();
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
                                                    let tid = st_r.selected_id().get();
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
                                    st_m.mobile_busy(),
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
    open_sig: ReadSignal<bool>,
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
                        move || st_el.detected_editors().get(),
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
                        move || !st_eh.detected_editors().get().is_empty(),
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
            let tid = st_dis.selected_id().get();
            st_dis.is_task_lifecycle_busy(&tid)
        })
        .opacity(move || {
            let tid = st_op.selected_id().get();
            if st_op.is_task_lifecycle_busy(&tid) {
                0.45_f32
            } else {
                1.0_f32
            }
        })
        .accessibility_state(move || {
            let tid = st_a11y.selected_id().get();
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
            let tid = st_hov.selected_id().get();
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
            let tid = st_act.selected_id().get();
            if st_act.is_task_lifecycle_busy(&tid) {
                s
            } else {
                s.scale(0.97).opacity(0.92)
            }
        })
        .on_press(move || {
            let tid = st_press.selected_id().get();
            if !st_press.is_task_lifecycle_busy(&tid) {
                on_press(st_press.clone(), tid);
            }
        })
        .child(when(
            move || {
                let tid = st_dot.selected_id().get();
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
                let tid = st_txt.selected_id().get();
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
                        let tid = st_can.selected_id().get();
                        st_can.request_cancel_task(&tid);
                    },
                )
                .into_element()
            },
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
