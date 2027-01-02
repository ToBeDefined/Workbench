use crate::state::Store;
use crate::theme as t;
use crate::types::{
    MobileDevice, MobileRun, PoolSlot, WorktreeEntry, status_label_zh, status_tone,
};
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

pub fn task_verify_tab(st: Store) -> View {
    let st_ios = st.clone();
    let st_and = st.clone();
    let st_ref = st.clone();
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(10.0))
        .child(
            card()
                .p(px(12.0))
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_col()
                        .gap(px(3.0))
                        .child(k::heading("当前任务的移动端构建 / 安装 / UI 验证", 13.0))
                        .child(k::text_label(
                            "Server 自动申请设备租约（互斥防冲突），执行验证步骤并留存截图证据",
                            11.2,
                            t::text_muted(),
                        )),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(k::btn_small_loading(
                            "iOS 验证",
                            "验证中…",
                            st.mobile.mobile_busy,
                            k::BtnKind::Secondary,
                            "btn-verify-ios",
                            move || {
                                st_ios.mobile.mobile_platform_filter.set("ios".to_string());
                                st_ios.run_mobile_for_task();
                            },
                        ))
                        .child(k::btn_small_loading(
                            "Android 验证",
                            "验证中…",
                            st.mobile.mobile_busy,
                            k::BtnKind::Secondary,
                            "btn-verify-android",
                            move || {
                                st_and
                                    .mobile
                                    .mobile_platform_filter
                                    .set("android".to_string());
                                st_and.run_mobile_for_task();
                            },
                        ))
                        .child(k::btn_small(
                            "刷新记录",
                            k::BtnKind::Ghost,
                            "btn-refresh-task-mobile",
                            move || {
                                st_ref.load_mobile_runs_task();
                            },
                        )),
                ),
        )
        .child(mobile_runs_split(st, false))
}

pub fn pool_view(st: Store) -> View {
    let st_sub = st.clone();
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(k::heading("资源池 · 多工程并行互斥与移动设备", 15.0))
                .child(k::select_pills(
                    &[
                        ("pool", "并行目录池与工作区"),
                        ("worktrees", "Git Worktrees"),
                        ("devices", "移动模拟器与验证"),
                    ],
                    st.pool.pool_subtab,
                    move |v| st_sub.pool.pool_subtab.set(v),
                    "pool-sub-",
                )),
        )
        .child(pool_router(st))
}

fn pool_router(st: Store) -> AnyElement {
    let s1 = st.clone();
    let s2 = st.clone();
    let s3 = st.clone();
    view()
        .flex_1()
        .h_full()
        .child(when(
            move || s1.pool.pool_subtab.get() == "pool",
            move || pool_slots_section(s1.clone()).into_element(),
        ))
        .child(when(
            move || s2.pool.pool_subtab.get() == "worktrees",
            move || worktrees_section(s2.clone()).into_element(),
        ))
        .child(when(
            move || s3.pool.pool_subtab.get() == "devices",
            move || devices_section(s3.clone()).into_element(),
        ))
        .into_element()
}

fn pool_slots_section(st: Store) -> View {
    let st_im = st.clone();
    let st_list = st.clone();
    let st_empty = st.clone();
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(12.0))
        .child(
            card()
                .p(px(14.0))
                .flex_col()
                .gap(px(8.0))
                .child(k::heading(crate::ui_copy::POOL_IMPORT_HEADING, 12.5))
                .child(
                    view()
                        .flex_row()
                        .items_end()
                        .gap(px(8.0))
                        .child(
                            k::labeled_text_field(
                                "工程目录路径",
                                st.pool.pool_path,
                                crate::ui_copy::POOL_PATH_PLACEHOLDER,
                                "input-pool-path",
                                false,
                                34.0,
                            )
                            .flex_1(),
                        )
                        .child(k::btn(
                            "导入槽位",
                            k::BtnKind::Primary,
                            "btn-import-pool",
                            move || {
                                st_im.import_pool();
                            },
                        )),
                ),
        )
        .child(
            card().flex_1().h_full().child(
                scroll().w_full().h_full().child(
                    view()
                        .flex_col()
                        .gap(px(8.0))
                        .p(px(12.0))
                        .child(when(
                            move || st_empty.pool.resources.get().pool_slots.is_empty(),
                            || {
                                k::empty_state(
                                    "",
                                    "暂无并行目录池槽位",
                                    "在上方输入工程目录并点击「导入槽位」即可启用并行隔离池",
                                )
                                .into_element()
                            },
                        ))
                        .child(each(
                            move || st_list.pool.resources.get().pool_slots,
                            |p: &PoolSlot| p.id.clone(),
                            |item: ReadSignal<PoolSlot>, _| -> AnyElement {
                                pool_slot_row(&item.get()).into_element()
                            },
                        )),
                ),
            ),
        )
}

fn pool_slot_row(slot: &PoolSlot) -> View {
    let s = slot.clone();
    let lease = s
        .holder_task_id
        .as_ref()
        .map(|t| format!("占用任务：{t}"))
        .unwrap_or_default();
    let has_lease = !lease.is_empty();
    card()
        .p(px(12.0))
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            view()
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(k::text_label(
                            if s.label.is_empty() {
                                s.id.clone()
                            } else {
                                s.label.clone()
                            },
                            12.8,
                            t::text(),
                        ))
                        .child(k::pill(
                            if s.project_mode.is_empty() {
                                "目录".to_string()
                            } else {
                                s.project_mode.clone()
                            },
                            "accent",
                        )),
                )
                .child(k::mono_label(s.root_path, 11.0, t::text_muted()))
                .when(has_lease, move |v| {
                    v.child(k::text_label(lease.clone(), 11.0, t::accent_soft()))
                }),
        )
        .child(k::pill(status_label_zh(&s.state), status_tone(&s.state)))
}

fn worktrees_section(st: Store) -> View {
    let st_prune = st.clone();
    let st_ref = st.clone();
    let st_empty = st.clone();
    let st_list = st.clone();
    let st_row = st.clone();
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(12.0))
        .child(
            card()
                .p(px(14.0))
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_col()
                        .gap(px(4.0))
                        .child(k::heading("Git Worktrees · 独立任务工作树与清理", 12.8))
                        .child(k::text_label(
                            "管理单仓任务自动创建的隔离工作树；存在未提交或领先提交的目录受脏状态保护，需显式强制移除",
                            11.2,
                            t::text_muted(),
                        )),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(k::btn_small(
                            "Prune 清理元数据",
                            k::BtnKind::Secondary,
                            "btn-worktree-prune",
                            move || {
                                st_prune.prune_worktrees();
                            },
                        ))
                        .child(k::btn_small(
                            "刷新",
                            k::BtnKind::Ghost,
                            "btn-worktree-refresh",
                            move || {
                                st_ref.refresh_resources();
                            },
                        )),
                ),
        )
        .child(
            card().flex_1().h_full().child(
                scroll().w_full().h_full().child(
                    view()
                        .flex_col()
                        .gap(px(8.0))
                        .p(px(12.0))
                        .child(when(
                            move || st_empty.pool.resources.get().worktrees.is_empty(),
                            || {
                                k::empty_state(
                                    "",
                                    "暂无活跃或孤立 Git Worktree",
                                    "单仓任务以 worktree 模式运行时会自动在此展示，归档或删除时自动清理干净目录",
                                )
                                .into_element()
                            },
                        ))
                        .child(each(
                            move || st_list.pool.resources.get().worktrees,
                            |w: &WorktreeEntry| w.path.clone(),
                            move |item: ReadSignal<WorktreeEntry>, _| -> AnyElement {
                                worktree_row(&item.get(), st_row.clone()).into_element()
                            },
                        )),
                ),
            ),
        )
}

fn worktree_row(wt: &WorktreeEntry, st: Store) -> View {
    let w = wt.clone();
    let title = if w.orphan {
        "孤立 Worktree（无关联任务）".to_string()
    } else {
        let name = w
            .task_title
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(w.task_id.as_deref())
            .unwrap_or("未命名任务");
        match w.task_id.as_deref() {
            Some(tid) if tid != name => format!("{name} ({tid})"),
            _ => name.to_string(),
        }
    };
    let (state_label, state_tone) = if !w.exists {
        ("目录已缺失".to_string(), "warn")
    } else if w.clean {
        ("干净".to_string(), "ok")
    } else if w.dirty_count > 0 && w.ahead_of_repo_head > 0 {
        (
            format!("未提交 {} · 领先 {}", w.dirty_count, w.ahead_of_repo_head),
            "warn",
        )
    } else if w.dirty_count > 0 {
        (format!("未提交 {}", w.dirty_count), "warn")
    } else {
        (format!("领先 {} 提交", w.ahead_of_repo_head), "warn")
    };
    let repo_label = w
        .repo_root
        .as_deref()
        .map(|r| format!("源仓库：{r}"))
        .unwrap_or_default();
    let has_repo = !repo_label.is_empty();
    let can_open = w.exists;
    let needs_force = w.exists && !w.clean;

    let open_path = w.path.clone();
    let st_open = st.clone();
    let rm_path = w.path.clone();
    let rm_tid = w.task_id.clone();
    let st_rm = st.clone();

    card()
        .p(px(12.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(k::text_label(title, 12.6, t::text()))
                        .child(k::pill(state_label, state_tone))
                        .when(w.orphan, |v| v.child(k::pill("孤立", "bad"))),
                )
                .child(k::mono_label(w.path, 11.0, t::text_muted()))
                .when(has_repo, move |v| {
                    v.child(k::mono_label(repo_label.clone(), 10.5, t::text_sec()))
                }),
        )
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .when(can_open, move |v| {
                    let p = open_path.clone();
                    let s = st_open.clone();
                    v.child(k::btn_small(
                        "Finder 打开",
                        k::BtnKind::Ghost,
                        "btn-worktree-row-open",
                        move || {
                            s.open_path_in_finder(&p);
                        },
                    ))
                })
                .child(k::btn_small(
                    if needs_force {
                        "强制移除"
                    } else {
                        "移除"
                    },
                    if needs_force {
                        k::BtnKind::Danger
                    } else {
                        k::BtnKind::Secondary
                    },
                    if needs_force {
                        "btn-worktree-row-force-remove"
                    } else {
                        "btn-worktree-row-remove"
                    },
                    move || {
                        st_rm.remove_worktree(&rm_path, rm_tid.as_deref(), needs_force);
                    },
                )),
        )
}

fn inline_error_strip(
    detail: String,
    retry_test_id: &'static str,
    on_retry: impl Fn() + 'static,
) -> View {
    view()
        .w_full()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(t::bad().opacity(0.08))
        .border(px(1.0))
        .border_color(t::bad().opacity(0.28))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            k::text_label(format!("刷新失败：{detail}"), 11.0, t::tone_color("bad"))
                .flex_1()
                .number_of_lines(2),
        )
        .child(k::btn_small(
            "重试",
            k::BtnKind::Secondary,
            retry_test_id,
            on_retry,
        ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MobileDeviceCapabilities {
    pub can_boot: bool,
    pub can_shutdown: bool,
}

pub fn derive_mobile_device_capabilities(d: &MobileDevice) -> MobileDeviceCapabilities {
    let key = device_key(d);
    let is_leased = d.lease_state.eq_ignore_ascii_case("leased")
        || d.lease_state.eq_ignore_ascii_case("busy")
        || d.holder_task_id
            .as_deref()
            .is_some_and(|h| !h.trim().is_empty());
    if is_leased {
        return MobileDeviceCapabilities {
            can_boot: false,
            can_shutdown: false,
        };
    }

    let state = d.state.trim().to_ascii_lowercase();
    let is_booted = matches!(state.as_str(), "booted" | "running" | "online" | "device");
    let is_shutdown = matches!(
        state.as_str(),
        "shutdown" | "shut_down" | "stopped" | "offline" | "off"
    );

    let is_ios = key.starts_with("ios:");
    let is_android_serial = key.starts_with("android:") && !key.starts_with("android-avd:");

    MobileDeviceCapabilities {
        can_boot: is_ios && is_shutdown,
        can_shutdown: is_booted && (is_ios || is_android_serial),
    }
}

fn devices_section(st: Store) -> View {
    let st_pf = st.clone();
    let st_dev_load = st.clone();
    let st_dev_err_c = st.clone();
    let st_dev_err_b = st.clone();
    let st_dev_inline_c = st.clone();
    let st_dev_inline_b = st.clone();
    let st_dev_empty = st.clone();
    let st_dev_empty_act = st.clone();
    let st_dev_ref = st.clone();
    let st_ref_dev = st.clone();
    let st_ref_runs = st.clone();

    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(12.0))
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
                        .child(k::select_pills(
                            &[("ios", "iOS"), ("android", "Android"), ("all", "全部")],
                            st.mobile.mobile_platform_filter,
                            move |v| st_pf.set_mobile_platform_filter(&v),
                            "mob-pf-",
                        ))
                        .child(k::btn_small(
                            "刷新设备",
                            k::BtnKind::Secondary,
                            "btn-refresh-devices",
                            move || {
                                st_ref_dev.load_mobile_devices();
                            },
                        )),
                )
                .child(k::btn_small(
                    "刷新验证记录",
                    k::BtnKind::Ghost,
                    "btn-refresh-mobile-runs",
                    move || {
                        st_ref_runs.load_recent_mobile_runs();
                    },
                )),
        )
        .child(
            card()
                .max_h(px(230.0))
                .p(px(10.0))
                .child(
                    scroll()
                        .w_full()
                        .h_full()
                        .child(
                            view()
                                .flex_col()
                                .gap(px(6.0))
                                .child(when(
                                    move || {
                                        st_dev_load.mobile.mobile_devices_state.get().is_loading()
                                            && st_dev_load.mobile.mobile_devices.get().is_empty()
                                    },
                                    || {
                                        k::loading_state(
                                            "正在加载移动设备…",
                                            "mobile-devices-loading",
                                        )
                                        .into_element()
                                    },
                                ))
                                .child(when(
                                    move || {
                                        st_dev_err_c.mobile.mobile_devices_state.get().is_error()
                                            && st_dev_err_c.mobile.mobile_devices.get().is_empty()
                                    },
                                    move || {
                                        let msg = st_dev_err_b
                                            .mobile
                                            .mobile_devices_state
                                            .get()
                                            .error_message()
                                            .unwrap_or("加载失败")
                                            .to_string();
                                        let st_retry = st_dev_err_b.clone();
                                        k::error_state(
                                            "无法加载移动设备",
                                            msg,
                                            "重试",
                                            "btn-mobile-devices-retry",
                                            move || st_retry.load_mobile_devices(),
                                        )
                                        .into_element()
                                    },
                                ))
                                .child(when(
                                    move || {
                                        st_dev_inline_c.mobile.mobile_devices_state.get().is_error()
                                            && !st_dev_inline_c.mobile.mobile_devices.get().is_empty()
                                    },
                                    move || {
                                        let msg = st_dev_inline_b
                                            .mobile
                                            .mobile_devices_state
                                            .get()
                                            .error_message()
                                            .unwrap_or("加载失败")
                                            .to_string();
                                        let st_retry = st_dev_inline_b.clone();
                                        inline_error_strip(
                                            msg,
                                            "btn-mobile-devices-inline-retry",
                                            move || st_retry.load_mobile_devices(),
                                        )
                                        .into_element()
                                    },
                                ))
                                .child(when(
                                    move || {
                                        !st_dev_empty.mobile.mobile_devices_state.get().is_loading()
                                            && !st_dev_empty.mobile.mobile_devices_state.get().is_error()
                                            && st_dev_empty.mobile.mobile_devices.get().is_empty()
                                    },
                                    move || {
                                        let st_r = st_dev_empty_act.clone();
                                        k::empty_state_with_action(
                                            "",
                                            "未检测到可用移动设备或模拟器",
                                            "确认本机已安装 Xcode Simulator 或 Android AVD，然后点击「刷新设备」",
                                            "刷新设备",
                                            k::BtnKind::Secondary,
                                            "btn-mobile-devices-empty-refresh",
                                            move || st_r.load_mobile_devices(),
                                        )
                                        .into_element()
                                    },
                                ))
                                .child(each(
                                    move || st_dev_ref.mobile.mobile_devices.get(),
                                    |d: &MobileDevice| device_key(d),
                                    {
                                        let st_row = st.clone();
                                        move |item: ReadSignal<MobileDevice>, _| -> AnyElement {
                                            device_row(&item.get(), st_row.clone()).into_element()
                                        }
                                    },
                                )),
                        ),
                ),
        )
        .child(view().flex_1().h_full().child(mobile_runs_split(st, true)))
}

fn device_key(d: &MobileDevice) -> String {
    if !d.lease_key.is_empty() {
        d.lease_key.clone()
    } else if !d.id.is_empty() {
        d.id.clone()
    } else {
        d.udid.clone()
    }
}

fn device_action_btn(
    st: Store,
    key: String,
    action: &'static str,
    label: &'static str,
    busy_label: &'static str,
    kind: k::BtnKind,
    on_press: impl Fn(Store, String) + 'static,
) -> nsh_base::ButtonElement {
    let (base_bg, hover_bg, fg, border) = match kind {
        k::BtnKind::Ok => (
            t::ok().opacity(0.12),
            t::ok().opacity(0.21),
            t::tone_color("ok"),
            t::ok().opacity(0.28),
        ),
        _ => (
            t::hover_tint(0.0),
            t::hover_tint(0.065),
            t::text_sec(),
            t::hover_tint(0.0),
        ),
    };
    let k_dis = key.clone();
    let k_op = key.clone();
    let k_a11y = key.clone();
    let k_hov = key.clone();
    let k_press = key.clone();
    let k_dot = key.clone();
    let k_txt = key;

    let st_dis = st.clone();
    let st_op = st.clone();
    let st_a11y = st.clone();
    let st_hov = st.clone();
    let st_press = st.clone();
    let st_dot = st.clone();
    let st_txt = st;

    nsh_base::button()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .border_curve(BorderCurve::Continuous)
        .bg(base_bg)
        .border(px(1.0))
        .border_color(border)
        .cursor_pointer()
        .disabled(move || st_dis.mobile_device_busy_action(&k_dis).is_some())
        .opacity(move || {
            if st_op.mobile_device_busy_action(&k_op).is_some() {
                0.45_f32
            } else {
                1.0_f32
            }
        })
        .accessibility_state(move || {
            let active = st_a11y.mobile_device_busy_action(&k_a11y);
            nsh_core::AccessibilityState {
                busy: active == Some(action),
                disabled: active.is_some(),
                ..Default::default()
            }
        })
        .hover(move |s| {
            if st_hov.mobile_device_busy_action(&k_hov).is_some() {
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
        .on_press(move || {
            if st_press.mobile_device_busy_action(&k_press).is_none() {
                on_press(st_press.clone(), k_press.clone());
            }
        })
        .child(when(
            move || st_dot.mobile_device_busy_action(&k_dot) == Some(action),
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
                if st_txt.mobile_device_busy_action(&k_txt) == Some(action) {
                    k::sh(busy_label)
                } else {
                    k::sh(label)
                }
            })
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .number_of_lines(1),
        )
}

fn device_row(d: &MobileDevice, st: Store) -> View {
    let s = d.clone();
    let key = device_key(d);
    let caps = derive_mobile_device_capabilities(d);
    let lease_label = status_label_zh(&s.lease_state);
    let key_boot_cond = key.clone();
    let key_boot_btn = key.clone();
    let key_down_cond = key.clone();
    let key_down_btn = key;
    let st_boot_cond = st.clone();
    let st_boot_btn = st.clone();
    let st_down_cond = st.clone();
    let st_down_btn = st;

    card()
        .px(px(12.0))
        .py(px(8.0))
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            view()
                .flex_col()
                .gap(px(2.0))
                .child(k::text_label(s.name, 12.2, t::text()))
                .child(k::text_label(
                    format!("{} · {} · 租约 {}", s.platform, s.runtime, lease_label),
                    10.8,
                    t::text_muted(),
                )),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(when(
                    move || {
                        caps.can_boot
                            || st_boot_cond.mobile_device_busy_action(&key_boot_cond)
                                == Some("boot")
                    },
                    move || {
                        device_action_btn(
                            st_boot_btn.clone(),
                            key_boot_btn.clone(),
                            "boot",
                            "无头启动",
                            "启动中…",
                            k::BtnKind::Ok,
                            |store, dev_key| store.boot_mobile(&dev_key),
                        )
                        .into_element()
                    },
                ))
                .child(when(
                    move || {
                        caps.can_shutdown
                            || st_down_cond.mobile_device_busy_action(&key_down_cond)
                                == Some("shutdown")
                    },
                    move || {
                        device_action_btn(
                            st_down_btn.clone(),
                            key_down_btn.clone(),
                            "shutdown",
                            "关闭",
                            "关闭中…",
                            k::BtnKind::Ghost,
                            |store, dev_key| store.shutdown_mobile(&dev_key),
                        )
                        .into_element()
                    },
                ))
                .child(k::pill(status_label_zh(&s.state), status_tone(&s.state))),
        )
}

fn mobile_runs_split(st: Store, from_all: bool) -> View {
    let runs_sig = if from_all {
        st.mobile.mobile_all_runs
    } else {
        st.mobile.mobile_runs
    };
    let runs_state_sig = if from_all {
        st.mobile.mobile_all_runs_state
    } else {
        st.mobile.mobile_runs_state
    };
    let sel_run_sig = if from_all {
        st.mobile.mobile_all_sel_run
    } else {
        st.mobile.mobile_sel_run
    };
    let shot_uri_sig = if from_all {
        st.mobile.mobile_all_shot_uri
    } else {
        st.mobile.mobile_shot_uri
    };

    let st_err_retry = st.clone();
    let st_inline_retry = st.clone();
    let st_empty_retry = st.clone();
    let st_rows = st.clone();
    let st_shot_uri = st.clone();
    let st_zoom = st.clone();

    let loading_tid = if from_all {
        "pool-mobile-runs-loading"
    } else {
        "task-mobile-runs-loading"
    };
    let retry_tid = if from_all {
        "btn-pool-mobile-runs-retry"
    } else {
        "btn-task-mobile-runs-retry"
    };
    let inline_retry_tid = if from_all {
        "btn-pool-mobile-runs-inline-retry"
    } else {
        "btn-task-mobile-runs-inline-retry"
    };

    view()
        .flex_1()
        .h_full()
        .flex_row()
        .gap(px(10.0))
        .child(
            card()
                .w(px(330.0))
                .min_w(px(330.0))
                .h_full()
                .overflow_hidden()
                .child(
                    scroll().w_full().h_full().child(
                        view()
                            .flex_col()
                            .gap(px(6.0))
                            .p(px(8.0))
                            .child(when(
                                move || {
                                    runs_state_sig.get().is_loading() && runs_sig.get().is_empty()
                                },
                                move || {
                                    k::loading_state("正在加载移动验证记录…", loading_tid)
                                        .into_element()
                                },
                            ))
                            .child(when(
                                move || {
                                    runs_state_sig.get().is_error() && runs_sig.get().is_empty()
                                },
                                move || {
                                    let msg = runs_state_sig
                                        .get()
                                        .error_message()
                                        .unwrap_or("加载失败")
                                        .to_string();
                                    let st_r = st_err_retry.clone();
                                    k::error_state(
                                        "无法加载移动验证记录",
                                        msg,
                                        "重试",
                                        retry_tid,
                                        move || {
                                            if from_all {
                                                st_r.load_recent_mobile_runs();
                                            } else {
                                                st_r.load_mobile_runs_task();
                                            }
                                        },
                                    )
                                    .into_element()
                                },
                            ))
                            .child(when(
                                move || {
                                    runs_state_sig.get().is_error() && !runs_sig.get().is_empty()
                                },
                                move || {
                                    let msg = runs_state_sig
                                        .get()
                                        .error_message()
                                        .unwrap_or("加载失败")
                                        .to_string();
                                    let st_r = st_inline_retry.clone();
                                    inline_error_strip(msg, inline_retry_tid, move || {
                                        if from_all {
                                            st_r.load_recent_mobile_runs();
                                        } else {
                                            st_r.load_mobile_runs_task();
                                        }
                                    })
                                    .into_element()
                                },
                            ))
                            .child(when(
                                move || {
                                    !runs_state_sig.get().is_loading()
                                        && !runs_state_sig.get().is_error()
                                        && runs_sig.get().is_empty()
                                },
                                move || {
                                    if from_all {
                                        let st_r = st_empty_retry.clone();
                                        k::empty_state_with_action(
                                            "",
                                            "暂无移动验证记录",
                                            "在任务工作区的「移动端验证」标签中发起验证后，记录将汇总展示于此",
                                            "刷新记录",
                                            k::BtnKind::Secondary,
                                            "btn-pool-mobile-runs-empty-refresh",
                                            move || st_r.load_recent_mobile_runs(),
                                        )
                                        .into_element()
                                    } else {
                                        k::empty_state(
                                            "",
                                            "暂无移动验证记录",
                                            "点击上方「iOS 验证」或「Android 验证」启动真机/模拟器验证",
                                        )
                                        .into_element()
                                    }
                                },
                            ))
                            .child(each(
                                move || runs_sig.get(),
                                |r: &MobileRun| r.id.clone(),
                                move |item: ReadSignal<MobileRun>,
                                      idx: ReadSignal<usize>|
                                      -> AnyElement {
                                    let st_r = st_rows.clone();
                                    let r = item.get();
                                    let idx_v = idx.get();
                                    let idx_bg = idx_v;
                                    let tone = if r.passed {
                                        "ok"
                                    } else {
                                        status_tone(&r.status)
                                    };
                                    let title = format!(
                                        "{} · {}",
                                        r.platform.to_uppercase(),
                                        if r.passed {
                                            "通过".to_string()
                                        } else {
                                            status_label_zh(&r.status)
                                        }
                                    );
                                    let dur = format!("{} ms", r.duration_ms);
                                    let summary = crate::timeline::truncate_chars(&r.summary, 56);
                                    let idx_sel = idx_v;
                                    k::interactive_row("", move || {
                                        st_r.select_mobile_run(idx_v, from_all)
                                    })
                                    .w_full()
                                    .p(px(10.0))
                                    .rounded(px(10.0))
                                    .selected(move || sel_run_sig.get() == idx_sel)
                                    .bg(move || {
                                        if sel_run_sig.get() == idx_bg {
                                            t::chip_bg()
                                        } else {
                                            t::card_alt()
                                        }
                                    })
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        view()
                                            .flex_row()
                                            .justify_between()
                                            .child(k::text_label(title, 12.0, t::tone_color(tone)))
                                            .child(k::text_label(dur, 10.5, t::text_muted())),
                                    )
                                    .child(k::text_label(summary, 11.0, t::text_sec()))
                                    .into_element()
                                },
                            )),
                    ),
                ),
        )
        .child(
            card()
                .flex_1()
                .h_full()
                .p(px(12.0))
                .flex_col()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::heading("验证截图证据", 12.5))
                        .child(
                            k::btn_small(
                                "放大查看",
                                k::BtnKind::Secondary,
                                "btn-zoom-shot",
                                move || {
                                    if !shot_uri_sig.get().is_empty() {
                                        st_zoom.set_mobile_sel_from_all(from_all);
                                        st_zoom.mobile.shot_zoom_open.set(true);
                                    }
                                },
                            )
                            .disabled(move || shot_uri_sig.get().is_empty())
                            .opacity(move || {
                                if shot_uri_sig.get().is_empty() {
                                    0.45_f32
                                } else {
                                    1.0_f32
                                }
                            })
                            .accessibility_state(move || nsh_core::AccessibilityState {
                                disabled: shot_uri_sig.get().is_empty(),
                                ..Default::default()
                            }),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.0))
                        .bg(t::well())
                        .overflow_hidden()
                        .child(when(
                            move || shot_uri_sig.get().is_empty(),
                            move || {
                                k::text_label(
                                    "暂无截图证据（运行移动验证后自动加载）",
                                    12.0,
                                    t::text_muted(),
                                )
                                .into_element()
                            },
                        ))
                        .child(when(
                            move || !shot_uri_sig.get().is_empty(),
                            move || {
                                captioned_screenshot(
                                    st_shot_uri.clone(),
                                    Some(from_all),
                                    "mobile-shot-caption-inline",
                                )
                                .into_element()
                            },
                        )),
                )
                .child(screenshot_strip(st, from_all)),
        )
}

pub fn format_screenshot_caption(run: Option<&MobileRun>, shot_idx: usize) -> String {
    let Some(r) = run else {
        return format!("移动端验证截图 · 第 {} 张截图", shot_idx + 1);
    };
    let platform = if r.platform.trim().is_empty() {
        "移动设备".to_string()
    } else {
        r.platform.to_uppercase()
    };
    let status = if r.passed {
        "通过".to_string()
    } else {
        status_label_zh(&r.status).to_string()
    };
    let total = r.screenshots.len().max(1);
    let idx_display = (shot_idx + 1).min(total);
    let summary = r.summary.trim();
    if summary.is_empty() {
        format!("{platform} · {status} · 第 {idx_display}/{total} 张截图")
    } else {
        format!(
            "{platform} · {status} · 第 {idx_display}/{total} 张截图 · {}",
            crate::timeline::truncate_chars(summary, 64)
        )
    }
}

fn current_mobile_run(st: &Store, from_all: Option<bool>) -> Option<MobileRun> {
    let use_all = from_all.unwrap_or_else(|| st.mobile.mobile_sel_from_all.get());
    let (runs, idx) = if use_all {
        (
            st.mobile.mobile_all_runs.get(),
            st.mobile.mobile_all_sel_run.get(),
        )
    } else {
        (st.mobile.mobile_runs.get(), st.mobile.mobile_sel_run.get())
    };
    runs.get(idx).cloned()
}

fn current_mobile_shot_idx(st: &Store, from_all: Option<bool>) -> usize {
    let use_all = from_all.unwrap_or_else(|| st.mobile.mobile_sel_from_all.get());
    if use_all {
        st.mobile.mobile_all_sel_shot.get()
    } else {
        st.mobile.mobile_sel_shot.get()
    }
}

fn current_mobile_shot_uri(st: &Store, from_all: Option<bool>) -> String {
    let use_all = from_all.unwrap_or_else(|| st.mobile.mobile_sel_from_all.get());
    if use_all {
        st.mobile.mobile_all_shot_uri.get()
    } else {
        st.mobile.mobile_shot_uri.get()
    }
}

fn captioned_screenshot(st: Store, from_all: Option<bool>, caption_test_id: &str) -> View {
    let st_uri = st.clone();
    let st_alt = st.clone();
    let st_cap = st;
    view()
        .w_full()
        .h_full()
        .flex_col()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            view()
                .flex_1()
                .w_full()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .child(
                    image(move || ImageSrc::from(current_mobile_shot_uri(&st_uri, from_all)))
                        .label(move || {
                            let run = current_mobile_run(&st_alt, from_all);
                            k::sh(format_screenshot_caption(
                                run.as_ref(),
                                current_mobile_shot_idx(&st_alt, from_all),
                            ))
                        })
                        .max_w_full()
                        .max_h_full()
                        .object_fit(ResizeMode::Contain),
                ),
        )
        .child(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(6.0))
                .bg(t::card_alt())
                .border_t(px(1.0))
                .border_color(t::hairline())
                .child(
                    text(move || {
                        let run = current_mobile_run(&st_cap, from_all);
                        k::sh(format_screenshot_caption(
                            run.as_ref(),
                            current_mobile_shot_idx(&st_cap, from_all),
                        ))
                    })
                    .text_size(px(11.2))
                    .text_color(t::text_sec())
                    .number_of_lines(2)
                    .test_id(caption_test_id),
                ),
        )
}

fn screenshot_strip(st: Store, from_all: bool) -> View {
    let runs_sig = if from_all {
        st.mobile.mobile_all_runs
    } else {
        st.mobile.mobile_runs
    };
    let sel_run_sig = if from_all {
        st.mobile.mobile_all_sel_run
    } else {
        st.mobile.mobile_sel_run
    };
    let sel_shot_sig = if from_all {
        st.mobile.mobile_all_sel_shot
    } else {
        st.mobile.mobile_sel_shot
    };
    let st_row = st;
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text("步骤截图：")
                .text_size(px(10.5))
                .text_color(t::text_muted())
                .self_center(),
        )
        .child(
            scroll().horizontal().h(px(30.0)).flex_1().child(
                view()
                    .h_full()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(each(
                        move || {
                            let runs = runs_sig.get();
                            let idx = sel_run_sig.get();
                            runs.get(idx)
                                .map(|r| r.screenshots.clone())
                                .unwrap_or_default()
                        },
                        |p: &String| p.clone(),
                        move |p: ReadSignal<String>, idx: ReadSignal<usize>| -> AnyElement {
                            let st_c = st_row.clone();
                            let i = idx.get();
                            let label = format!("截图 {}", i + 1);
                            k::interactive_row("", move || {
                                let path = p.get();
                                st_c.select_mobile_shot_at_scoped(from_all, i, &path);
                            })
                            .flex_row()
                            .items_center()
                            .min_h(px(k::MIN_POINTER_TARGET_PX))
                            .min_w(px(k::MIN_POINTER_TARGET_PX))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(7.0))
                            .selected(move || sel_shot_sig.get() == i)
                            .border(px(1.0))
                            .border_color(move || {
                                if sel_shot_sig.get() == i {
                                    t::accent()
                                } else {
                                    t::hairline()
                                }
                            })
                            .bg(move || {
                                if sel_shot_sig.get() == i {
                                    t::accent().opacity(0.14)
                                } else {
                                    t::card_alt()
                                }
                            })
                            .hover(move |s| {
                                if sel_shot_sig.get() == i {
                                    s
                                } else {
                                    s.bg(t::muted())
                                }
                            })
                            .child(
                                text(label)
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || {
                                        if sel_shot_sig.get() == i {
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
            ),
        )
}

pub fn shot_zoom_modal(st: Store) -> AnyElement {
    let st_open = st.mobile.shot_zoom_open;
    let st_dismiss = st.clone();
    let st_close = st.clone();
    let st_shot = st.clone();
    k::modal_card(
        st_open,
        "modal-shot-zoom",
        820.0,
        620.0,
        move || st_dismiss.mobile.shot_zoom_open.set(false),
        move || {
            let st_close_in = st_close.clone();
            let st_shot_in = st_shot.clone();
            view()
                .flex_col()
                .child(k::modal_header(
                    "验证截图放大",
                    "Server 原始 PNG 证据",
                    move || {
                        st_close_in.mobile.shot_zoom_open.set(false);
                    },
                    "btn-close-shot-zoom",
                ))
                .child(
                    view()
                        .h(px(500.0))
                        .items_center()
                        .justify_center()
                        .p(px(10.0))
                        .child(captioned_screenshot(
                            st_shot_in,
                            None,
                            "mobile-shot-caption-zoom",
                        )),
                )
                .into_element()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(key: &str, state: &str, lease_state: &str, holder: Option<&str>) -> MobileDevice {
        MobileDevice {
            lease_key: key.to_string(),
            state: state.to_string(),
            lease_state: lease_state.to_string(),
            holder_task_id: holder.map(ToString::to_string),
            ..MobileDevice::default()
        }
    }

    #[test]
    fn device_capabilities_gate_boot_and_shutdown_by_platform_state_and_lease() {
        // Non-leased shutdown iOS simulator: can boot, cannot shutdown
        assert_eq!(
            derive_mobile_device_capabilities(&device("ios:UDID-1", "Shutdown", "free", None)),
            MobileDeviceCapabilities {
                can_boot: true,
                can_shutdown: false,
            }
        );

        // Non-leased booted iOS simulator: cannot boot, can shutdown
        assert_eq!(
            derive_mobile_device_capabilities(&device("ios:UDID-1", "Booted", "free", None)),
            MobileDeviceCapabilities {
                can_boot: false,
                can_shutdown: true,
            }
        );

        // Leased booted iOS simulator: neither boot nor shutdown
        assert_eq!(
            derive_mobile_device_capabilities(&device(
                "ios:UDID-1",
                "Booted",
                "leased",
                Some("task_1")
            )),
            MobileDeviceCapabilities {
                can_boot: false,
                can_shutdown: false,
            }
        );

        // Running Android serial device (non-leased): cannot boot, can shutdown
        assert_eq!(
            derive_mobile_device_capabilities(&device(
                "android:emulator-5554",
                "running",
                "free",
                None
            )),
            MobileDeviceCapabilities {
                can_boot: false,
                can_shutdown: true,
            }
        );

        // Android AVD key: never boot or shutdown
        assert_eq!(
            derive_mobile_device_capabilities(&device(
                "android-avd:Pixel_8",
                "shutdown",
                "free",
                None
            )),
            MobileDeviceCapabilities {
                can_boot: false,
                can_shutdown: false,
            }
        );
        assert_eq!(
            derive_mobile_device_capabilities(&device(
                "android-avd:Pixel_8",
                "running",
                "free",
                None
            )),
            MobileDeviceCapabilities {
                can_boot: false,
                can_shutdown: false,
            }
        );
    }
}
