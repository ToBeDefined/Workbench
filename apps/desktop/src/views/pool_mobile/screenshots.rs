use super::inline_error_strip;
use crate::state::{DesktopIntent, Store};
use crate::theme as t;
use crate::types::{MobileRun, status_label_zh, status_tone};
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

pub(super) fn mobile_runs_split(st: Store, from_all: bool) -> View {
    let runs_sig = if from_all {
        st.mobile_all_runs()
    } else {
        st.mobile_runs()
    };
    let runs_state_sig = if from_all {
        st.mobile_all_runs_state()
    } else {
        st.mobile_runs_state()
    };
    let sel_run_sig = if from_all {
        st.mobile_all_sel_run()
    } else {
        st.mobile_sel_run()
    };
    let shot_uri_sig = if from_all {
        st.mobile_all_shot_uri()
    } else {
        st.mobile_shot_uri()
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
                                    st_zoom.dispatch(DesktopIntent::OpenShotZoom { from_all });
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
    let use_all = from_all.unwrap_or_else(|| st.mobile_sel_from_all().get());
    let (runs, idx) = if use_all {
        (st.mobile_all_runs().get(), st.mobile_all_sel_run().get())
    } else {
        (st.mobile_runs().get(), st.mobile_sel_run().get())
    };
    runs.get(idx).cloned()
}

fn current_mobile_shot_idx(st: &Store, from_all: Option<bool>) -> usize {
    let use_all = from_all.unwrap_or_else(|| st.mobile_sel_from_all().get());
    if use_all {
        st.mobile_all_sel_shot().get()
    } else {
        st.mobile_sel_shot().get()
    }
}

fn current_mobile_shot_uri(st: &Store, from_all: Option<bool>) -> String {
    let use_all = from_all.unwrap_or_else(|| st.mobile_sel_from_all().get());
    if use_all {
        st.mobile_all_shot_uri().get()
    } else {
        st.mobile_shot_uri().get()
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
        st.mobile_all_runs()
    } else {
        st.mobile_runs()
    };
    let sel_run_sig = if from_all {
        st.mobile_all_sel_run()
    } else {
        st.mobile_sel_run()
    };
    let sel_shot_sig = if from_all {
        st.mobile_all_sel_shot()
    } else {
        st.mobile_sel_shot()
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
    let st_open = st.shot_zoom_open();
    let st_dismiss = st.clone();
    let st_close = st.clone();
    let st_shot = st.clone();
    k::modal_card(
        st_open,
        "modal-shot-zoom",
        820.0,
        620.0,
        move || st_dismiss.dispatch(DesktopIntent::CloseShotZoom),
        move || {
            let st_close_in = st_close.clone();
            let st_shot_in = st_shot.clone();
            view()
                .flex_col()
                .child(k::modal_header(
                    "验证截图放大",
                    "Server 原始 PNG 证据",
                    move || {
                        st_close_in.dispatch(DesktopIntent::CloseShotZoom);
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
