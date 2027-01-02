use crate::state::Store;
use crate::ui_kit as k;
use crate::ui_kit::{Metric, Paint};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use workstation_desktop_core::{
    ComposerAttachment, ComposerAttachmentKind, ComposerTarget, MAX_COMPOSER_ATTACHMENTS,
    MentionCandidate, MentionCandidateKind, detect_at_mention, filter_mention_candidates,
    format_byte_size,
};

pub fn composer_attachment_chips(st: Store, target: ComposerTarget) -> AnyElement {
    let prefix = target.prefix();
    let st_cond = st.clone();
    let st_body = st;
    when(
        move || !st_cond.attachments_signal(target).get().is_empty(),
        move || {
            let st_list = st_body.clone();
            let st_rm = st_body.clone();
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .gap(k::Space::Sm.to_points())
                .test_id(&format!("attachments-strip-{prefix}"))
                .child(each(
                    move || st_list.attachments_signal(target).get(),
                    |item: &ComposerAttachment| item.id.clone(),
                    move |item: ReadSignal<ComposerAttachment>,
                          _idx: ReadSignal<usize>|
                          -> AnyElement {
                        let att = item.get();
                        let att_id = att.id.clone();
                        let st_btn = st_rm.clone();
                        let rm_tid = format!("btn-remove-att-{prefix}");
                        let chip_tid = format!("attachment-chip-{prefix}-{}", att.id);

                        let leading: AnyElement = match (att.kind, att.preview_uri.clone()) {
                            (ComposerAttachmentKind::Image, Some(uri)) => view()
                                .w(Metric::HeightStatusStrip.points())
                                .h(Metric::HeightStatusStrip.points())
                                .rounded(Metric::CornerChip.points())
                                .overflow_hidden()
                                .bg(Paint::Panel.color())
                                .border(Metric::StrokeOutline.points())
                                .border_color(Paint::Divider.color())
                                .child(
                                    image(move || ImageSrc::from(uri.clone()))
                                        .w(Metric::HeightStatusStrip.points())
                                        .h(Metric::HeightStatusStrip.points())
                                        .object_fit(ResizeMode::Cover),
                                )
                                .into_element(),
                            (ComposerAttachmentKind::File, _) => text("@")
                                .text_size(Metric::TypeCaption.points())
                                .font_weight(FontWeight::BOLD)
                                .text_color(Paint::ActionSurface.color())
                                .into_element(),
                            (ComposerAttachmentKind::Diff, _) => text("±")
                                .text_size(Metric::TypeSmall.points())
                                .font_weight(FontWeight::BOLD)
                                .text_color(Paint::Warning.color())
                                .into_element(),
                            (ComposerAttachmentKind::Image, None) => text("IMG")
                                .text_size(Metric::InsetLabel.points())
                                .font_weight(FontWeight::BOLD)
                                .text_color(Paint::Success.color())
                                .into_element(),
                        };

                        let mut chip = view()
                            .flex_row()
                            .items_center()
                            .gap(k::Space::Sm.to_points())
                            .px(k::Space::Md.to_points())
                            .py(k::Space::Xs.to_points())
                            .rounded(Metric::CornerControl.points())
                            .bg(Paint::AlternatePanel.color())
                            .border(Metric::StrokeOutline.points())
                            .border_color(Paint::Outline.color())
                            .test_id(&chip_tid)
                            .child(leading)
                            .child(
                                view()
                                    .flex_col()
                                    .gap(Metric::StrokeOutline.points())
                                    .child(
                                        text(att.label.clone())
                                            .text_size(Metric::TypeCaption.points())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(Paint::Body.color())
                                            .number_of_lines(1),
                                    )
                                    .child(
                                        text(if let Some(sz) = att.byte_size {
                                            format_byte_size(sz)
                                        } else {
                                            att.detail.clone()
                                        })
                                        .text_size(Metric::InsetLabel.points())
                                        .font_family("SF Mono, Menlo, monospace")
                                        .text_color(Paint::Hint.color())
                                        .number_of_lines(1),
                                    ),
                            );

                        chip = chip.child(
                            k::interactive_row(&rm_tid, move || {
                                st_btn.remove_attachment(target, &att_id);
                            })
                            .w(Metric::InsetBlock.points())
                            .h(Metric::InsetBlock.points())
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(Paint::Error.color().opacity(0.18)))
                            .child(
                                text("×")
                                    .text_size(Metric::TypeLabel.points())
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(Paint::Hint.color()),
                            ),
                        );

                        chip.into_element()
                    },
                ))
                .into_element()
        },
    )
    .into_element()
}

pub fn composer_mention_picker(st: Store, target: ComposerTarget) -> AnyElement {
    let prefix = target.prefix();
    let st_eff = st.clone();
    effect(move || {
        let text_val = st_eff.composer_text_signal(target).get();
        if detect_at_mention(&text_val).is_some() {
            st_eff.load_mention_candidates_for(target);
        }
    });

    let st_cond = st.clone();
    let st_body = st;
    when(
        move || {
            st_cond.mention_picker_signal(target).get()
                || detect_at_mention(&st_cond.composer_text_signal(target).get()).is_some()
        },
        move || {
            let st_close = st_body.clone();
            let st_load = st_body.clone();
            let st_empty = st_body.clone();
            let st_list = st_body.clone();
            let st_pick = st_body.clone();

            view()
                .w_full()
                .flex_col()
                .gap(Metric::InsetDense.points())
                .p(k::Space::Md.to_points())
                .rounded(Metric::CornerInput.points())
                .bg(Paint::Panel.color())
                .border(Metric::StrokeOutline.points())
                .border_color(Paint::Action.color().opacity(0.45))
                .test_id(&format!("mention-picker-{prefix}"))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::text_label(
                            "@ 引用仓库文件或 Git Diff（点击附加到上下文）",
                            10.8,
                            Paint::ActionSurface.color(),
                        ))
                        .child(
                            k::interactive_row(&format!("btn-close-mention-{prefix}"), move || {
                                st_close.close_mention_picker(target);
                            })
                            .px(k::Space::Sm.to_points())
                            .py(k::Space::Xxs.to_points())
                            .rounded(Metric::CornerChip.points())
                            .hover(|s| s.bg(Paint::AlternatePanel.color()))
                            .child(k::text_label(
                                "收起",
                                10.5,
                                Paint::Hint.color(),
                            )),
                        ),
                )
                .child(when(
                    move || st_load.mention_loading().get(),
                    || {
                        k::text_label("正在加载仓库文件与 Diff 列表…", 10.8, Paint::Hint.color())
                            .into_element()
                    },
                ))
                .child(when(
                    move || {
                        if st_empty.mention_loading().get() {
                            return false;
                        }
                        let q = detect_at_mention(&st_empty.composer_text_signal(target).get())
                            .unwrap_or_default();
                        filter_mention_candidates(
                            &st_empty.mention_files().get(),
                            &st_empty.mention_diffs().get(),
                            &q,
                        )
                        .is_empty()
                    },
                    || {
                        k::text_label(
                            "暂无匹配的文件或 Diff（请先选择工程目录）",
                            10.8,
                            Paint::Hint.color(),
                        )
                        .into_element()
                    },
                ))
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(Metric::InsetCompact.points())
                        .child(each(
                            move || {
                                let q =
                                    detect_at_mention(&st_list.composer_text_signal(target).get())
                                        .unwrap_or_default();
                                filter_mention_candidates(
                                    &st_list.mention_files().get(),
                                    &st_list.mention_diffs().get(),
                                    &q,
                                )
                            },
                            |cand: &MentionCandidate| format!("{:?}:{}", cand.kind, cand.label),
                            move |cand_sig: ReadSignal<MentionCandidate>,
                                  _idx: ReadSignal<usize>|
                                  -> AnyElement {
                                let cand = cand_sig.get();
                                let cand_click = cand.clone();
                                let st_click = st_pick.clone();
                                let slug = match cand.kind {
                                    MentionCandidateKind::DiffAll => "diff-all".to_string(),
                                    MentionCandidateKind::Diff => {
                                        format!("diff-{}", cand.path.replace(['/', '.', ' '], "-"))
                                    }
                                    MentionCandidateKind::File => {
                                        format!("file-{}", cand.path.replace(['/', '.', ' '], "-"))
                                    }
                                };
                                let tid = format!("mention-item-{prefix}-{slug}");
                                let badge = match cand.kind {
                                    MentionCandidateKind::File => "@",
                                    MentionCandidateKind::Diff | MentionCandidateKind::DiffAll => {
                                        "±"
                                    }
                                };
                                let badge_color = match cand.kind {
                                    MentionCandidateKind::File => Paint::ActionSurface.color(),
                                    MentionCandidateKind::Diff | MentionCandidateKind::DiffAll => {
                                        Paint::Warning.color()
                                    }
                                };
                                k::interactive_row(&tid, move || {
                                    st_click.select_mention_candidate(target, &cand_click);
                                })
                                .w_full()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(k::Space::Md.to_points())
                                .px(k::Space::Md.to_points())
                                .py(Metric::InsetDense.points())
                                .rounded(Metric::CornerCompact.points())
                                .hover(|s| s.bg(Paint::AlternatePanel.color()))
                                .child(
                                    view()
                                        .flex_1()
                                        .flex_row()
                                        .items_center()
                                        .gap(k::Space::Sm.to_points())
                                        .child(
                                            text(badge)
                                                .text_size(Metric::TypeCaption.points())
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(badge_color),
                                        )
                                        .child(
                                            text(cand.label.clone())
                                                .text_size(Metric::TypeAnnotation.points())
                                                .font_family("SF Mono, Menlo, monospace")
                                                .text_color(Paint::Body.color())
                                                .number_of_lines(1),
                                        ),
                                )
                                .child(
                                    text(cand.subtitle.clone())
                                        .text_size(Metric::TypeMicro.points())
                                        .text_color(Paint::Hint.color()),
                                )
                                .into_element()
                            },
                        )),
                )
                .into_element()
        },
    )
    .into_element()
}

pub fn composer_attachment_toolbar(st: Store, target: ComposerTarget) -> View {
    let prefix = target.prefix();
    let st_mention = st.clone();
    let st_diff = st.clone();
    let st_paste = st.clone();
    let st_pick = st.clone();
    let st_count = st;

    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(k::Space::Md.to_points())
        .test_id(&format!("attachment-toolbar-{prefix}"))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(k::Space::Sm.to_points())
                .child(k::btn_small(
                    "@ 文件",
                    k::BtnKind::Ghost,
                    &format!("btn-mention-{prefix}"),
                    move || st_mention.toggle_mention_picker(target),
                ))
                .child(k::btn_small(
                    "± Diff",
                    k::BtnKind::Ghost,
                    &format!("btn-attach-diff-{prefix}"),
                    move || st_diff.attach_diff(target, None),
                ))
                .child(k::btn_small(
                    "粘贴图片",
                    k::BtnKind::Ghost,
                    &format!("btn-paste-image-{prefix}"),
                    move || st_paste.paste_clipboard_image(target),
                ))
                .child(k::btn_small(
                    "选择图片",
                    k::BtnKind::Ghost,
                    &format!("btn-pick-image-{prefix}"),
                    move || st_pick.pick_image_file(target),
                )),
        )
        .child(
            text(move || {
                let n = st_count.attachments_signal(target).get().len();
                if n == 0 {
                    k::sh("输入 @ 引用文件/Diff，或粘贴截图")
                } else {
                    k::sh(format!("已附加 {n}/{MAX_COMPOSER_ATTACHMENTS}"))
                }
            })
            .text_size(Metric::TypeBadge.points())
            .text_color(Paint::Hint.color()),
        )
}
