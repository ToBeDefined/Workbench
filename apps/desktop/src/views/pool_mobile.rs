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
                            st.mobile_busy,
                            k::BtnKind::Secondary,
                            "btn-verify-ios",
                            move || {
                                st_ios.mobile_platform_filter.set("ios".to_string());
                                st_ios.run_mobile_for_task();
                            },
                        ))
                        .child(k::btn_small_loading(
                            "Android 验证",
                            "验证中…",
                            st.mobile_busy,
                            k::BtnKind::Secondary,
                            "btn-verify-android",
                            move || {
                                st_and.mobile_platform_filter.set("android".to_string());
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
                    st.pool_subtab,
                    move |v| st_sub.pool_subtab.set(v),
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
            move || s1.pool_subtab.get() == "pool",
            move || pool_slots_section(s1.clone()).into_element(),
        ))
        .child(when(
            move || s2.pool_subtab.get() == "worktrees",
            move || worktrees_section(s2.clone()).into_element(),
        ))
        .child(when(
            move || s3.pool_subtab.get() == "devices",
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
                                st.pool_path,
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
                            move || st_empty.resources.get().pool_slots.is_empty(),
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
                            move || st_list.resources.get().pool_slots,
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
                            move || st_empty.resources.get().worktrees.is_empty(),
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
                            move || st_list.resources.get().worktrees,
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

fn devices_section(st: Store) -> View {
    let st_pf = st.clone();
    let st_dev_ref = st.clone();
    let st_dev_empty = st.clone();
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
                            st.mobile_platform_filter,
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
                .max_h(px(210.0))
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
                                    move || st_dev_empty.mobile_devices.get().is_empty(),
                                    || {
                                        k::empty_state(
                                            "",
                                            "未检测到可用移动设备或模拟器",
                                            "确认本机已安装 Xcode Simulator 或 Android AVD，然后点击「刷新设备」",
                                        )
                                        .into_element()
                                    },
                                ))
                                .child(each(
                                    move || st_dev_ref.mobile_devices.get(),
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

fn device_row(d: &MobileDevice, st: Store) -> View {
    let s = d.clone();
    let key_boot = device_key(d);
    let key_down = device_key(d);
    let st_b = st.clone();
    let st_s = st.clone();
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
                    format!("{} · {} · 租约 {}", s.platform, s.runtime, s.lease_state),
                    10.8,
                    t::text_muted(),
                )),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(k::btn_small(
                    "无头启动",
                    k::BtnKind::Ok,
                    "",
                    move || st_b.boot_mobile(&key_boot),
                ))
                .child(k::btn_small("关闭", k::BtnKind::Ghost, "", move || {
                    st_s.shutdown_mobile(&key_down)
                }))
                .child(k::pill(status_label_zh(&s.state), status_tone(&s.state))),
        )
}

fn mobile_runs_split(st: Store, from_all: bool) -> View {
    let st_runs = st.clone();
    let st_runs_empty = st.clone();
    let st_rows = st.clone();
    let st_shot_cond = st.clone();
    let st_shot_uri_cond = st.clone();
    let st_shot_uri = st.clone();
    let st_zoom = st.clone();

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
                                    if from_all {
                                        st_runs_empty.mobile_all_runs.get().is_empty()
                                    } else {
                                        st_runs_empty.mobile_runs.get().is_empty()
                                    }
                                },
                                || {
                                    k::empty_state(
                                        "",
                                        "暂无移动验证记录",
                                        "点击上方「iOS 验证」或「Android 验证」启动真机/模拟器验证",
                                    )
                                    .into_element()
                                },
                            ))
                            .child(each(
                                move || {
                                    if from_all {
                                        st_runs.mobile_all_runs.get()
                                    } else {
                                        st_runs.mobile_runs.get()
                                    }
                                },
                                |r: &MobileRun| r.id.clone(),
                                move |item: ReadSignal<MobileRun>,
                                      idx: ReadSignal<usize>|
                                      -> AnyElement {
                                    let st_bg = st_rows.clone();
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
                                    let st_sel = st_rows.clone();
                                    let idx_sel = idx_v;
                                    k::interactive_row("", move || {
                                        st_r.select_mobile_run(idx_v, from_all)
                                    })
                                    .w_full()
                                    .p(px(10.0))
                                    .rounded(px(10.0))
                                    .selected(move || st_sel.mobile_sel_run.get() == idx_sel)
                                    .bg(move || {
                                        if st_bg.mobile_sel_run.get() == idx_bg {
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
                        .child(k::btn_small(
                            "放大查看",
                            k::BtnKind::Secondary,
                            "btn-zoom-shot",
                            move || {
                                if !st_zoom.mobile_shot_uri.get().is_empty() {
                                    st_zoom.shot_zoom_open.set(true);
                                }
                            },
                        )),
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
                            move || st_shot_cond.mobile_shot_uri.get().is_empty(),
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
                            move || !st_shot_uri_cond.mobile_shot_uri.get().is_empty(),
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
    let use_all = from_all.unwrap_or_else(|| st.mobile_sel_from_all.get());
    let idx = st.mobile_sel_run.get();
    let primary = if use_all {
        st.mobile_all_runs.get()
    } else {
        st.mobile_runs.get()
    };
    if let Some(run) = primary.get(idx).cloned() {
        return Some(run);
    }
    let fallback = if use_all {
        st.mobile_runs.get()
    } else {
        st.mobile_all_runs.get()
    };
    fallback.get(idx).cloned()
}

fn captioned_screenshot(st: Store, from_all: Option<bool>, caption_test_id: &str) -> View {
    let st_uri = st.mobile_shot_uri;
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
                    image(move || ImageSrc::from(st_uri.get()))
                        .label(move || {
                            let run = current_mobile_run(&st_alt, from_all);
                            k::sh(format_screenshot_caption(
                                run.as_ref(),
                                st_alt.mobile_sel_shot.get(),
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
                            st_cap.mobile_sel_shot.get(),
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
    let st_list = st.clone();
    let st_row = st.clone();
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
                            let runs = if from_all {
                                st_list.mobile_all_runs.get()
                            } else {
                                st_list.mobile_runs.get()
                            };
                            let idx = st_list.mobile_sel_run.get();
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
                                st_c.select_mobile_shot_at(i, &path);
                            })
                            .flex_row()
                            .items_center()
                            .min_h(px(k::MIN_POINTER_TARGET_PX))
                            .min_w(px(k::MIN_POINTER_TARGET_PX))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(7.0))
                            .bg(t::card_alt())
                            .hover(|s| s.bg(t::muted()))
                            .child(k::text_label(label, 10.5, t::text_sec()))
                            .into_element()
                        },
                    )),
            ),
        )
}

pub fn shot_zoom_modal(st: Store) -> AnyElement {
    let st_open = st.shot_zoom_open;
    let st_dismiss = st.clone();
    let st_close = st.clone();
    let st_shot = st.clone();
    k::modal_card(
        st_open,
        "modal-shot-zoom",
        820.0,
        620.0,
        move || st_dismiss.shot_zoom_open.set(false),
        move || {
            let st_close_in = st_close.clone();
            let st_shot_in = st_shot.clone();
            view()
                .flex_col()
                .child(k::modal_header(
                    "验证截图放大",
                    "Server 原始 PNG 证据",
                    move || {
                        st_close_in.shot_zoom_open.set(false);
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
