use crate::state::{DiffTarget, Store};
use crate::types::{PrCheckItem, PrCommentItem};
use crate::ui_kit as k;
use crate::ui_kit::card;
use crate::ui_kit::{Metric, Paint};
use nsh_base::{MarkdownOptions, text_view};
use nsh_core::prelude::*;

fn mr_ci_checks_card(st: Store) -> View {
    let st_cnt = st.clone();
    let st_list = st.clone();
    let st_empty = st.clone();
    let st_send = st.clone();
    let st_ref = st.clone();

    card()
        .test_id("mr-ci-checks-panel")
        .flex_1()
        .max_h(Metric::HeightMrMeta.points())
        .p(Metric::InsetField.points())
        .flex_col()
        .gap(k::Space::Sm.to_points())
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(k::Space::Md.to_points())
                .child(k::text_label("CI Checks", 12.2, Paint::Body.color()))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(k::Space::Sm.to_points())
                        .child(k::text_label_dyn(
                            move || {
                                let checks = st_cnt.mr_checks().get();
                                let failed = checks.iter().filter(|c| c.status == "fail").count();
                                let pending =
                                    checks.iter().filter(|c| c.status == "pending").count();
                                if checks.is_empty() {
                                    k::sh("0 checks")
                                } else if failed > 0 {
                                    k::sh(format!("{failed} failing"))
                                } else if pending > 0 {
                                    k::sh(format!("{pending} pending"))
                                } else {
                                    k::sh(format!("{} passed", checks.len()))
                                }
                            },
                            10.8,
                            Paint::Hint.color(),
                        ))
                        .child(k::btn_small_loading(
                            "↻",
                            "…",
                            st.mr_checks_loading(),
                            k::BtnKind::Ghost,
                            "btn-refresh-pr-checks",
                            move || st_ref.refresh_github_pr_checks(false),
                        )),
                ),
        )
        .child(
            scroll().flex_1().w_full().child(
                view()
                    .flex_col()
                    .gap(k::Space::Xs.to_points())
                    .child(when(
                        move || {
                            !st_empty.mr_checks_loading().get()
                                && st_empty.mr_checks().get().is_empty()
                        },
                        || {
                            k::text_label(
                                "No CI checks reported for this PR.",
                                11.2,
                                Paint::Hint.color(),
                            )
                            .into_element()
                        },
                    ))
                    .child(each(
                        move || {
                            st_list
                                .mr_checks()
                                .get()
                                .into_iter()
                                .enumerate()
                                .collect::<Vec<(usize, PrCheckItem)>>()
                        },
                        |(idx, c): &(usize, PrCheckItem)| format!("{idx}:{}", c.name),
                        move |item: ReadSignal<(usize, PrCheckItem)>, _| -> AnyElement {
                            let (idx, chk) = item.get();
                            let st_click = st_send.clone();
                            let chk_click = chk.clone();
                            let is_fail = chk.status == "fail";
                            let (icon, icon_col, pill_lbl, pill_tone) = match chk.status.as_str() {
                                "pass" => ("✓", Paint::Success.color(), "Pass", "ok"),
                                "fail" => ("✗", Paint::Error.color(), "Fail", "bad"),
                                _ => ("◷", Paint::Warning.color(), "Pending", "warn"),
                            };
                            view()
                                .w_full()
                                .px(k::Space::Md.to_points())
                                .py(Metric::InsetDense.points())
                                .rounded(Metric::CornerCompact.points())
                                .bg(if is_fail {
                                    Paint::StatusSurface("bad").color()
                                } else {
                                    Paint::AlternatePanel.color()
                                })
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(k::Space::Md.to_points())
                                .child(
                                    view()
                                        .flex_1()
                                        .flex_row()
                                        .items_center()
                                        .gap(k::Space::Sm.to_points())
                                        .child(k::text_label(icon, 11.5, icon_col))
                                        .child(k::mono_label(
                                            chk.name.clone(),
                                            11.2,
                                            Paint::Body.color(),
                                        )),
                                )
                                .child(if is_fail {
                                    k::btn_small(
                                        "Send to Agent",
                                        k::BtnKind::Primary,
                                        &format!("btn-send-check-{idx}"),
                                        move || st_click.send_ci_check_to_agent(&chk_click),
                                    )
                                    .into_element()
                                } else {
                                    k::pill(pill_lbl, pill_tone).into_element()
                                })
                                .into_element()
                        },
                    )),
            ),
        )
}

fn mr_review_comments_card(st: Store) -> View {
    let st_cnt = st.clone();
    let st_list = st.clone();
    let st_empty = st.clone();
    let st_send = st.clone();

    card()
        .test_id("mr-review-comments-panel")
        .flex_1()
        .max_h(Metric::HeightMrMeta.points())
        .p(Metric::InsetField.points())
        .flex_col()
        .gap(k::Space::Sm.to_points())
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(k::Space::Md.to_points())
                .child(k::text_label("Review Comments", 12.2, Paint::Body.color()))
                .child(k::text_label_dyn(
                    move || {
                        let n = st_cnt.mr_comments().get().len();
                        k::sh(format!("{n} comments"))
                    },
                    10.8,
                    Paint::Hint.color(),
                )),
        )
        .child(
            scroll().flex_1().w_full().child(
                view()
                    .flex_col()
                    .gap(k::Space::Sm.to_points())
                    .child(when(
                        move || {
                            !st_empty.mr_comments_loading().get()
                                && st_empty.mr_comments().get().is_empty()
                        },
                        || {
                            k::text_label("No reviewer comments yet.", 11.2, Paint::Hint.color())
                                .into_element()
                        },
                    ))
                    .child(each(
                        move || {
                            st_list
                                .mr_comments()
                                .get()
                                .into_iter()
                                .enumerate()
                                .collect::<Vec<(usize, PrCommentItem)>>()
                        },
                        |(idx, c): &(usize, PrCommentItem)| format!("{idx}:{}", c.id),
                        move |item: ReadSignal<(usize, PrCommentItem)>, _| -> AnyElement {
                            let (idx, c) = item.get();
                            let st_click = st_send.clone();
                            let c_click = c.clone();
                            let loc = c.path.as_ref().map(|p| match c.line {
                                Some(l) if l > 0 => format!("{p}:{l}"),
                                _ => p.clone(),
                            });
                            view()
                                .w_full()
                                .p(k::Space::Md.to_points())
                                .rounded(Metric::CornerButton.points())
                                .bg(Paint::AlternatePanel.color())
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(k::Space::Md.to_points())
                                .child(
                                    view()
                                        .flex_1()
                                        .flex_col()
                                        .gap(Metric::InsetCompact.points())
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap(k::Space::Sm.to_points())
                                                .child(k::text_label(
                                                    format!("@{}", c.author),
                                                    11.2,
                                                    Paint::Body.color(),
                                                ))
                                                .when_some(loc, |v, l| {
                                                    v.child(k::mono_label(
                                                        l,
                                                        10.4,
                                                        Paint::ActionSurface.color(),
                                                    ))
                                                }),
                                        )
                                        .child(
                                            text(c.body.clone())
                                                .text_size(Metric::TypeAnnotation.points())
                                                .text_color(Paint::Hint.color())
                                                .number_of_lines(2),
                                        ),
                                )
                                .child(k::btn_small(
                                    "Send to Agent",
                                    k::BtnKind::Secondary,
                                    &format!("btn-send-comment-{idx}"),
                                    move || st_click.send_pr_comment_to_agent(&c_click),
                                ))
                                .into_element()
                        },
                    )),
            ),
        )
}

pub(super) fn mr_detail_diff(st: Store) -> View {
    let st_num = st.clone();
    let st_title = st.clone();
    let st_desc = st.clone();
    let st_open_url = st.clone();
    let st_open_dis = st.clone();
    let st_open_op = st.clone();
    let st_ref = st.clone();
    let st_gh_strip = st.clone();
    let st_gh_checks = st.clone();
    let st_gh_comments = st.clone();

    let detail_card = card()
        .max_h(Metric::HeightMrFiles.points())
        .p(k::Space::Lg.to_points())
        .flex_col()
        .gap(k::Space::Sm.to_points())
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(k::Space::Md.to_points())
                .child(
                    view()
                        .flex_1()
                        .flex_row()
                        .items_center()
                        .gap(k::Space::Sm.to_points())
                        .child(k::text_label_dyn(
                            move || {
                                let d = st_num.mr_detail().get();
                                if d.iid > 0 {
                                    let prefix = if st_num.mr_provider().get() == "github" {
                                        "#"
                                    } else {
                                        "!"
                                    };
                                    k::sh(format!("{prefix}{}", d.iid))
                                } else {
                                    k::sh("")
                                }
                            },
                            12.0,
                            Paint::Hint.color(),
                        ))
                        .child(
                            text(move || k::sh(st_title.mr_detail().get().title))
                                .text_size(Metric::TypeBody.points())
                                .font_weight(FontWeight::BOLD)
                                .text_color(Paint::Body.color())
                                .flex_1()
                                .number_of_lines(1),
                        ),
                )
                .child(
                    k::btn_small(
                        "Open in Browser",
                        k::BtnKind::Secondary,
                        "btn-open-mr-url",
                        move || {
                            let u = st_open_url.mr_detail().get().web_url;
                            if !u.trim().is_empty() {
                                spawn(async move {
                                    let _ = open_url(u).await;
                                });
                            }
                        },
                    )
                    .disabled(move || st_open_dis.mr_detail().get().web_url.trim().is_empty())
                    .opacity(move || {
                        if st_open_op.mr_detail().get().web_url.trim().is_empty() {
                            0.45_f32
                        } else {
                            1.0_f32
                        }
                    }),
                ),
        )
        .child(
            scroll().max_h(Metric::HeightMrScroll.points()).child(
                text_view()
                    .w_full()
                    .markdown(move || k::some_sh(st_desc.mr_detail().get().description))
                    .options(MarkdownOptions {
                        streaming: false,
                        math: false,
                        ..Default::default()
                    }),
            ),
        );

    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(Metric::InsetField.points())
        .child(detail_card)
        .child(when(
            move || st_gh_strip.mr_provider().get() == "github" && st_gh_strip.mr_sel().get() > 0,
            move || {
                view()
                    .w_full()
                    .flex_row()
                    .gap(Metric::InsetField.points())
                    .child(mr_ci_checks_card(st_gh_checks.clone()))
                    .child(mr_review_comments_card(st_gh_comments.clone()))
                    .into_element()
            },
        ))
        .child(
            view()
                .flex_1()
                .h_full()
                .child(crate::views::diff_panel::diff_panel(
                    st.mr_files(),
                    st.mr_patch(),
                    st.mr_summary(),
                    st.mr_diff_sel(),
                    st.mr_all_files(),
                    st.mr_diff_layout(),
                    st.mr_diff_loading(),
                    st.mr_diff_error(),
                    DiffTarget::Mr,
                    "该 Merge Request 暂无文件差异",
                    "选择左侧 Merge Request 或点击刷新以加载远端代码变更",
                    move || {
                        let iid = st_ref.mr_sel().get();
                        if iid != 0 {
                            st_ref.select_mr(iid);
                        } else {
                            st_ref.refresh_mr_view();
                        }
                    },
                    None,
                    st,
                    "mr-",
                    false,
                )),
        )
}
