use super::selected_diff_file;
use crate::state::{DesktopIntent, Store};
use crate::types::{DiffFileEntry, DiffReviewComment};
use crate::ui_kit as k;
use crate::ui_kit::card;
use crate::ui_kit::{Metric, Paint};
use nsh_core::prelude::*;
use std::sync::Arc;

pub(super) fn review_drawer(
    st: Store,
    files_sig: ReadSignal<Arc<Vec<Arc<DiffFileEntry>>>>,
    sel_sig: ReadSignal<usize>,
    all_sig: ReadSignal<bool>,
    prefix: &str,
) -> View {
    let prefix_s = prefix.to_string();
    let st_close = st.clone();
    let st_count = st.clone();
    let st_add = st.clone();
    let st_list = st.clone();
    let st_rem = st.clone();
    let st_clear = st.clone();
    let st_clear_cancel = st.clone();
    let st_clear_cond = st.clone();
    let st_clear_cond2 = st.clone();
    let st_clear_dis = st.clone();
    let st_clear_op = st.clone();
    let st_clear_click = st.clone();
    let st_send = st.clone();
    let st_send_lbl = st.clone();
    let st_send_op = st.clone();
    let p_rem = prefix_s.clone();
    let p_clr = prefix_s.clone();
    let p_clr_confirm = prefix_s.clone();

    card()
        .w(Metric::WidthReviewDrawer.points())
        .min_w(Metric::WidthReviewDrawer.points())
        .h_full()
        .p(k::Space::Lg.to_points())
        .flex_col()
        .gap(k::Space::Md.to_points())
        .overflow_hidden()
        .test_id(&format!("{prefix_s}review-drawer"))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(k::Space::Sm.to_points())
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(k::Space::Sm.to_points())
                        .child(k::heading("Diff 评审批注", 13.0))
                        .child(k::pill(
                            move || {
                                k::sh(format!("{} 条", st_count.diff_review_queue().get().len()))
                            },
                            "accent",
                        )),
                )
                .child(k::icon_button(
                    Some(k::icon_glyph("✕", Paint::Secondary.color(), 12.5).into_element()),
                    "关闭",
                    "关闭 Diff 评审批注",
                    k::BtnKind::Ghost,
                    &format!("{prefix_s}btn-close-review"),
                    move || st_close.dispatch(DesktopIntent::CloseDiffReview),
                )),
        )
        .child(
            k::well()
                .px(Metric::InsetRelaxed.points())
                .py(k::Space::Sm.to_points())
                .child(
                    text(move || {
                        if all_sig.get() {
                            return k::sh("全量 Patch 模式（切换「单文件」可精准锚定文件）");
                        }
                        let p = selected_diff_file(files_sig, sel_sig)
                            .map(|f| f.path.clone())
                            .unwrap_or_default();
                        if p.is_empty() {
                            k::sh("未选择文件（请先在左侧选择文件）")
                        } else {
                            k::sh(format!("锚定文件: {p}"))
                        }
                    })
                    .text_size(Metric::TypeCaption.points())
                    .font_family("SF Mono, Menlo, monospace")
                    .text_color(Paint::ActionSurface.color())
                    .number_of_lines(1),
                ),
        )
        .child(k::labeled_text_field(
            "行号或范围（可选）",
            st.diff.diff_review_line_range,
            "如 42 或 42-58",
            &format!("{prefix_s}input-review-lines"),
            false,
            32.0,
        ))
        .child(k::labeled_text_field(
            "评审意见",
            st.diff.diff_review_input,
            "输入针对当前文件的评审意见...",
            &format!("{prefix_s}input-review-comment"),
            true,
            74.0,
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(k::Space::Sm.to_points())
                .child(k::btn_small(
                    "加入评审队列",
                    k::BtnKind::Secondary,
                    &format!("{prefix_s}btn-add-review-comment"),
                    move || {
                        let p = selected_diff_file(files_sig, sel_sig)
                            .map(|f| f.path.clone())
                            .unwrap_or_default();
                        st_add.add_diff_review_comment(&p);
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(k::Space::Sm.to_points())
                        .child(when(
                            move || {
                                !st_clear_cond.diff_review_confirm_clear().get()
                                    || st_clear_cond.diff_review_queue().get().is_empty()
                            },
                            move || {
                                let st_dis = st_clear_dis.clone();
                                let st_op = st_clear_op.clone();
                                let st_ck = st_clear_click.clone();
                                k::btn_small(
                                    "清空",
                                    k::BtnKind::Ghost,
                                    &format!("{p_clr}btn-clear-review"),
                                    move || st_ck.request_clear_diff_review_comments(),
                                )
                                .disabled(move || st_dis.diff_review_queue().get().is_empty())
                                .opacity(move || {
                                    if st_op.diff_review_queue().get().is_empty() {
                                        0.45_f32
                                    } else {
                                        1.0_f32
                                    }
                                })
                                .into_element()
                            },
                        ))
                        .child(when(
                            move || {
                                st_clear_cond2.diff_review_confirm_clear().get()
                                    && !st_clear_cond2.diff_review_queue().get().is_empty()
                            },
                            move || {
                                let st_c = st_clear.clone();
                                let st_cancel = st_clear_cancel.clone();
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(k::Space::Xs.to_points())
                                    .child(k::btn_small(
                                        "确认清空?",
                                        k::BtnKind::Danger,
                                        &format!("{p_clr_confirm}btn-clear-review-confirm"),
                                        move || st_c.clear_diff_review_comments(),
                                    ))
                                    .child(k::btn_small(
                                        "取消",
                                        k::BtnKind::Ghost,
                                        &format!("{p_clr_confirm}btn-clear-review-cancel"),
                                        move || st_cancel.cancel_clear_diff_review_comments(),
                                    ))
                                    .into_element()
                            },
                        ))
                        .child({
                            let st_send_txt = st_send_op.clone();
                            k::async_action_button_small(
                                move || {
                                    if st_send_txt.diff_review_sending().get() {
                                        k::sh("发送中…")
                                    } else {
                                        k::sh("发送评审")
                                    }
                                },
                                None,
                                move || {
                                    st_send_op.diff_review_sending().get()
                                        || (st_send_lbl.diff_review_queue().get().is_empty()
                                            && st_send_lbl
                                                .diff
                                                .diff_review_input
                                                .get()
                                                .trim()
                                                .is_empty())
                                },
                                k::BtnKind::Primary,
                                &format!("{prefix_s}btn-send-review"),
                                move || {
                                    let p = selected_diff_file(files_sig, sel_sig)
                                        .map(|f| f.path.clone())
                                        .unwrap_or_default();
                                    st_send.submit_diff_review_comments(&p);
                                },
                            )
                        }),
                ),
        )
        .child(scroll().flex_1().w_full().child(
            view().flex_col().gap(k::Space::Sm.to_points()).child(each(
                move || st_list.diff_review_queue().get(),
                |c: &DiffReviewComment| c.id.clone(),
                move |item: ReadSignal<DiffReviewComment>, idx: ReadSignal<usize>| -> AnyElement {
                    let st_r = st_rem.clone();
                    let cid = item.get().id;
                    let rem_tid = format!("{p_rem}btn-remove-review-{}", idx.get());
                    k::flat_card()
                        .p(k::Space::Md.to_points())
                        .flex_col()
                        .gap(k::Space::Xs.to_points())
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(k::Space::Xs.to_points())
                                .child(
                                    text(move || {
                                        let c = item.get();
                                        if c.line_range.is_empty() {
                                            k::sh(c.path)
                                        } else {
                                            k::sh(format!("{}:{}", c.path, c.line_range))
                                        }
                                    })
                                    .text_size(Metric::TypeBadge.points())
                                    .font_family("SF Mono, Menlo, monospace")
                                    .text_color(Paint::ActionSurface.color())
                                    .flex_1()
                                    .number_of_lines(1),
                                )
                                .child(
                                    k::icon_button(
                                        Some(
                                            k::icon_glyph("✕", Paint::Secondary.color(), 11.5)
                                                .into_element(),
                                        ),
                                        "",
                                        "移除该条评审意见",
                                        k::BtnKind::Ghost,
                                        &rem_tid,
                                        move || st_r.remove_diff_review_comment(&cid),
                                    )
                                    .px(k::Space::Sm.to_points())
                                    .py(Metric::InsetCompact.points()),
                                ),
                        )
                        .child(
                            text(move || k::sh(item.get().body))
                                .text_size(Metric::TypeSmall.points())
                                .text_color(Paint::Secondary.color()),
                        )
                        .into_element()
                },
            )),
        ))
}
