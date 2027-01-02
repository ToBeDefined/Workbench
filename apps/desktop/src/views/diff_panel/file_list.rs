use crate::state::{DesktopIntent, DiffTarget, Store};
use crate::types::{ApplyToBaseFeedback, DiffFileEntry};
use crate::ui_kit as k;
use crate::ui_kit::{Metric, Paint};
use nsh_core::prelude::*;
use std::sync::Arc;

pub(super) fn apply_feedback_banner(st: Store, id_prefix: &str) -> View {
    let st_msg = st.clone();
    let st_act_lbl = st.clone();
    let st_act_click = st.clone();
    let st_dismiss = st.clone();
    let st_tone_border = st.clone();
    let st_tone_text = st.clone();
    let prefix = id_prefix.to_string();

    view()
        .w_full()
        .px(k::Space::Lg.to_points())
        .py(Metric::InsetRowPlus.points())
        .rounded(Metric::CornerInput.points())
        .bg(Paint::AlternatePanel.color())
        .border(Metric::StrokeOutline.points())
        .border_color(move || match st_tone_border.diff_apply_feedback().get() {
            Some(ApplyToBaseFeedback::Success { .. }) => Paint::Success.color(),
            _ => Paint::Error.color(),
        })
        .flex_row()
        .items_center()
        .justify_between()
        .gap(Metric::InsetField.points())
        .test_id(&format!("{prefix}apply-feedback-banner"))
        .child(
            text(move || match st_msg.diff_apply_feedback().get() {
                Some(ApplyToBaseFeedback::Success {
                    file_count,
                    additions,
                    deletions,
                    base_path,
                    worktree_kept,
                }) => {
                    let kept = if worktree_kept {
                        " · Worktree kept intact"
                    } else {
                        ""
                    };
                    k::sh(format!(
                        "✓ Applied {file_count} files (+{additions} -{deletions}) to local checkout {base_path}{kept}"
                    ))
                }
                Some(ApplyToBaseFeedback::Error { message, .. }) => k::sh(format!("✕ {message}")),
                None => k::sh(""),
            })
            .text_size(Metric::TypeDetail.points())
            .text_color(move || match st_tone_text.diff_apply_feedback().get() {
                Some(ApplyToBaseFeedback::Success { .. }) => Paint::Success.color(),
                _ => Paint::Error.color(),
            })
            .flex_shrink(1.0),
        )
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .gap(k::Space::Sm.to_points())
                .child(
                    k::interactive_row(&format!("{prefix}btn-apply-open-target"), move || {
                        match st_act_click.diff_apply_feedback().get() {
                            Some(ApplyToBaseFeedback::Success { base_path, .. }) => {
                                st_act_click.open_path_in_preferred_editor(&base_path);
                            }
                            Some(ApplyToBaseFeedback::Error { worktree_path, .. }) => {
                                st_act_click.open_path_in_preferred_editor(&worktree_path);
                            }
                            None => {}
                        }
                    })
                    .px(k::Space::Md.to_points())
                    .py(Metric::InsetCompactPlus.points())
                    .rounded(Metric::CornerCompact.points())
                    .bg(Paint::Button.color())
                    .hover(|s| s.bg(Paint::ButtonHover.color()))
                    .child(
                        text(move || {
                            let ed = st_act_lbl.preferred_editor_label();
                            match st_act_lbl.diff_apply_feedback().get() {
                                Some(ApplyToBaseFeedback::Success { .. }) => {
                                    k::sh(format!("Open Base Repo in {ed} ↗"))
                                }
                                Some(ApplyToBaseFeedback::Error { .. }) => {
                                    k::sh(format!("Open Worktree in {ed} ↗"))
                                }
                                None => k::sh(""),
                            }
                        })
                        .text_size(Metric::TypeAnnotation.points())
                        .text_color(Paint::ActionSurface.color()),
                    ),
                )
                .child(k::icon_button(
                    Some(k::icon_glyph("×", Paint::Secondary.color(), 12.5).into_element()),
                    "关闭",
                    "关闭应用状态提示",
                    k::BtnKind::Ghost,
                    &format!("{prefix}btn-apply-dismiss"),
                    move || st_dismiss.clear_apply_feedback(),
                )),
        )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn file_row(
    item: ReadSignal<Arc<DiffFileEntry>>,
    idx: ReadSignal<usize>,
    sel_sig: ReadSignal<usize>,
    all_sig: ReadSignal<bool>,
    target: DiffTarget,
    st: Store,
    prefix: &str,
    interactive: bool,
) -> View {
    let prefix_s = prefix.to_string();
    let st_sel = st.clone();
    let st_stage = st.clone();
    let st_stage_op = st.clone();
    let st_unstage = st.clone();
    let st_unstage_op = st.clone();
    let st_disc = st.clone();
    let st_disc_op = st.clone();

    let header_area = k::interactive_row("", move || {
        st_sel.dispatch(DesktopIntent::SelectDiffFile {
            target,
            index: idx.get(),
        });
    })
    .w_full()
    .flex_col()
    .gap(Metric::InsetCompact.points())
    .rounded(Metric::CornerCompact.points())
    .selected(move || !all_sig.get() && sel_sig.get() == idx.get())
    .child(
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(k::Space::Xs.to_points())
            .child(
                text(move || {
                    let f = item.get();
                    k::sh(f.path.rsplit('/').next().unwrap_or(&f.path))
                })
                .text_size(Metric::TypeLabel.points())
                .font_weight(FontWeight::MEDIUM)
                .text_color(Paint::Body.color())
                .flex_1()
                .number_of_lines(1),
            )
            .when(interactive, move |v| {
                v.child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(Metric::InsetCompact.points())
                        .flex_none()
                        .child(when(
                            move || item.get().staged,
                            move || mini_badge("已暂存", "ok").into_element(),
                        ))
                        .child(when(
                            move || item.get().unstaged,
                            move || {
                                let is_untracked = {
                                    let f = item.get();
                                    f.status == "added" && !f.staged
                                };
                                mini_badge(
                                    if is_untracked {
                                        "未跟踪"
                                    } else {
                                        "未暂存"
                                    },
                                    "warn",
                                )
                                .into_element()
                            },
                        )),
                )
            }),
    )
    .child(
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                text(move || {
                    let f = item.get();
                    let dir = f.path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                    k::sh(crate::timeline::truncate_chars(dir, 24))
                })
                .text_size(Metric::TypeMicro.points())
                .text_color(Paint::Hint.color())
                .number_of_lines(1),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(k::Space::Xs.to_points())
                    .child(
                        text(move || k::sh(format!("+{}", item.get().additions)))
                            .text_size(Metric::TypeMicro.points())
                            .font_family("Menlo, monospace")
                            .text_color(Paint::Success.color()),
                    )
                    .child(
                        text(move || k::sh(format!("-{}", item.get().deletions)))
                            .text_size(Metric::TypeMicro.points())
                            .font_family("Menlo, monospace")
                            .text_color(Paint::Error.color()),
                    ),
            ),
    );

    let mut row = view()
        .flex_col()
        .gap(k::Space::Xs.to_points())
        .px(k::Space::Md.to_points())
        .py(Metric::InsetRowPlus.points())
        .rounded(Metric::CornerControl.points())
        .bg(move || {
            if !all_sig.get() && sel_sig.get() == idx.get() {
                Paint::ActiveSegment.color()
            } else {
                Paint::Transparent.color()
            }
        })
        .hover(|s| s.bg(Paint::HoverQuiet.color()))
        .transition_colors()
        .duration(150.0)
        .child(header_area);

    if interactive {
        let p_st = prefix_s.clone();
        let p_un = prefix_s.clone();
        let p_di = prefix_s;
        row = row.child(
            view()
                .flex_row()
                .items_center()
                .gap(k::Space::Sm.to_points())
                .child(when(
                    move || {
                        let f = item.get();
                        !f.staged || f.unstaged
                    },
                    move || {
                        let st_c = st_stage.clone();
                        let st_op = st_stage_op.clone();
                        let tid = format!("{p_st}row-stage-{}", idx.get());
                        k::action_chip_async(
                            "暂存",
                            "ok",
                            move || st_op.diff_mutating().get(),
                            &tid,
                            move || {
                                st_c.stage_diff_file(&item.get().path);
                            },
                        )
                        .into_element()
                    },
                ))
                .child(when(
                    move || item.get().staged,
                    move || {
                        let st_c = st_unstage.clone();
                        let st_op = st_unstage_op.clone();
                        let tid = format!("{p_un}row-unstage-{}", idx.get());
                        k::action_chip_async(
                            "撤暂存",
                            "muted",
                            move || st_op.diff_mutating().get(),
                            &tid,
                            move || {
                                st_c.unstage_diff_file(&item.get().path);
                            },
                        )
                        .into_element()
                    },
                ))
                .child({
                    let st_c = st_disc.clone();
                    let st_op = st_disc_op.clone();
                    let tid = format!("{p_di}row-discard-{}", idx.get());
                    k::action_chip_async(
                        "丢弃",
                        "bad",
                        move || st_op.diff_mutating().get(),
                        &tid,
                        move || {
                            let f = item.get();
                            let untracked = f.status == "added" && !f.staged;
                            st_c.request_discard_diff_file(&f.path, untracked);
                        },
                    )
                }),
        );
    }

    row
}

fn mini_badge(label: &str, tone: &str) -> View {
    let tone_bg = tone.to_string();
    let tone_fg = tone.to_string();
    view()
        .px(Metric::InsetDense.points())
        .py(Metric::StrokeOutline.points())
        .rounded_full()
        .bg(move || Paint::StatusSurface(&tone_bg).color())
        .flex_none()
        .child(
            text(label.to_string())
                .text_size(Metric::TypeTiny.points())
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || Paint::Status(&tone_fg).color())
                .number_of_lines(1),
        )
}

pub(super) fn row_action_btn(
    label: &str,
    tone: &str,
    test_id: &str,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let tone_bg = tone.to_string();
    let tone_fg = tone.to_string();
    nsh_base::button()
        .px(k::Space::Sm.to_points())
        .py(k::Space::Xxs.to_points())
        .rounded(Metric::CornerChip.points())
        .cursor_pointer()
        .bg(move || Paint::StatusSurface(&tone_bg).color())
        .hover(|s| s.opacity(0.85))
        .focus_visible(|s| {
            s.ring(Metric::StrokeFocus.points())
                .ring_color(Paint::Focus.color())
                .border_color(Paint::Focus.color())
        })
        .on_press(on_press)
        .test_id(test_id)
        .child(
            text(label.to_string())
                .text_size(Metric::TypeDense.points())
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || Paint::Status(&tone_fg).color())
                .number_of_lines(1),
        )
}
