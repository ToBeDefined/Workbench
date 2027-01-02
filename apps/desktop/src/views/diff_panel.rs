use crate::state::{DesktopIntent, DiffTarget, Store};
use crate::theme as t;
use crate::types::{ApplyToBaseFeedback, DiffFileEntry, DiffReviewComment};
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_base::{DiffHunk, DiffLayout, DiffView, DiffViewApi, diff_view};
use nsh_core::prelude::*;
use std::sync::Arc;
use workstation_desktop_core::{build_single_hunk_patch, format_hunk_header};

pub(crate) fn select_diff_file_from_arc(
    files: &Arc<Vec<Arc<DiffFileEntry>>>,
    sel: usize,
) -> Option<Arc<DiffFileEntry>> {
    if files.is_empty() {
        return None;
    }
    let i = sel.min(files.len().saturating_sub(1));
    files.get(i).cloned()
}

pub(crate) fn selected_diff_file(
    files_sig: ReadSignal<Arc<Vec<Arc<DiffFileEntry>>>>,
    sel_sig: ReadSignal<usize>,
) -> Option<Arc<DiffFileEntry>> {
    let files = files_sig.get();
    select_diff_file_from_arc(&files, sel_sig.get())
}

#[allow(clippy::too_many_arguments)]
pub fn diff_panel(
    files_sig: ReadSignal<Arc<Vec<Arc<DiffFileEntry>>>>,
    patch_sig: ReadSignal<Arc<String>>,
    summary_sig: ReadSignal<String>,
    sel_sig: ReadSignal<usize>,
    all_sig: ReadSignal<bool>,
    layout_sig: ReadSignal<String>,
    loading_sig: ReadSignal<bool>,
    error_sig: ReadSignal<String>,
    target: DiffTarget,
    empty_title: &str,
    empty_subtitle: &str,
    on_refresh: impl Fn() + 'static,
    on_open_window: Option<fn(Store)>,
    st: Store,
    id_prefix: &str,
    interactive: bool,
) -> View {
    let cref = component_ref::<DiffView>();
    let cref_exp = cref;
    let cref_col = cref;
    let on_refresh = std::rc::Rc::new(on_refresh);
    let file_list_open = k::DisclosureState::new(true);

    let prefix = id_prefix.to_string();
    let mut right_tools: Vec<AnyElement> = Vec::new();

    right_tools.push(
        k::toggle_btn(
            move || {
                if file_list_open.is_open() {
                    "隐藏文件"
                } else {
                    "显示文件"
                }
            },
            move || file_list_open.is_open(),
            &format!("{prefix}btn-toggle-diff-files"),
            move || file_list_open.toggle(),
        )
        .into_element(),
    );

    if interactive {
        let st_stage = st.clone();
        let st_stage_op = st.clone();
        let p_stage = prefix.clone();
        right_tools.push(
            when(
                move || {
                    selected_diff_file(files_sig, sel_sig)
                        .map(|f| !f.staged || f.unstaged)
                        .unwrap_or(false)
                },
                move || {
                    let st_c = st_stage.clone();
                    let st_op = st_stage_op.clone();
                    k::async_action_button_small(
                        "暂存",
                        Some("暂存中…"),
                        move || st_op.diff_mutating().get(),
                        k::BtnKind::Ok,
                        &format!("{p_stage}btn-stage-file"),
                        move || {
                            if let Some(f) = selected_diff_file(files_sig, sel_sig) {
                                st_c.stage_diff_file(&f.path);
                            }
                        },
                    )
                    .into_element()
                },
            )
            .into_element(),
        );

        let st_unstage = st.clone();
        let st_unstage_op = st.clone();
        let p_unstage = prefix.clone();
        right_tools.push(
            when(
                move || {
                    selected_diff_file(files_sig, sel_sig)
                        .map(|f| f.staged)
                        .unwrap_or(false)
                },
                move || {
                    let st_c = st_unstage.clone();
                    let st_op = st_unstage_op.clone();
                    k::async_action_button_small(
                        "取消暂存",
                        Some("处理中…"),
                        move || st_op.diff_mutating().get(),
                        k::BtnKind::Secondary,
                        &format!("{p_unstage}btn-unstage-file"),
                        move || {
                            if let Some(f) = selected_diff_file(files_sig, sel_sig) {
                                st_c.unstage_diff_file(&f.path);
                            }
                        },
                    )
                    .into_element()
                },
            )
            .into_element(),
        );

        let st_disc = st.clone();
        let st_disc_op = st.clone();
        let p_disc = prefix.clone();
        right_tools.push(
            when(
                move || selected_diff_file(files_sig, sel_sig).is_some(),
                move || {
                    let st_c = st_disc.clone();
                    let st_op = st_disc_op.clone();
                    k::async_action_button_small(
                        "丢弃",
                        Some("处理中…"),
                        move || st_op.diff_mutating().get(),
                        k::BtnKind::Danger,
                        &format!("{p_disc}btn-discard-file"),
                        move || {
                            if let Some(f) = selected_diff_file(files_sig, sel_sig) {
                                let untracked = f.status == "added" && !f.staged;
                                st_c.request_discard_diff_file(&f.path, untracked);
                            }
                        },
                    )
                    .into_element()
                },
            )
            .into_element(),
        );

        let st_rev_lbl = st.clone();
        let st_rev_act = st.clone();
        let st_rev_tog = st.clone();
        right_tools.push(
            k::toggle_btn(
                move || {
                    let n = st_rev_lbl.diff_review_queue().get().len();
                    if n == 0 {
                        k::sh("评审批注")
                    } else {
                        k::sh(format!("评审批注 ({n})"))
                    }
                },
                move || st_rev_act.diff_review_open().get(),
                &format!("{prefix}btn-toggle-review"),
                move || st_rev_tog.toggle_diff_review(),
            )
            .into_element(),
        );

        let st_apply_vis = st.clone();
        let st_apply_act = st.clone();
        let p_apply = prefix.clone();
        right_tools.push(
            when(
                move || st_apply_vis.is_active_task_worktree(),
                move || {
                    let st_c = st_apply_act.clone();
                    k::btn_small_loading(
                        "Apply to Local",
                        "Applying…",
                        st_c.diff_apply_busy(),
                        k::BtnKind::Secondary,
                        &format!("{p_apply}btn-apply-to-local"),
                        move || st_c.apply_worktree_to_base(),
                    )
                    .into_element()
                },
            )
            .into_element(),
        );

        let st_deliver_cond = st.clone();
        let st_deliver = st.clone();
        let p_deliver = prefix.clone();
        right_tools.push(
            when(
                move || {
                    st_deliver_cond
                        .supports_feature(workstation_desktop_core::DesktopFeature::GitopsDeliver)
                },
                move || {
                    let st_d = st_deliver.clone();
                    k::btn_small(
                        "提交 & Draft PR/MR",
                        k::BtnKind::Primary,
                        &format!("{p_deliver}btn-open-deliver-modal"),
                        move || st_d.open_draft_pr_modal_from_local(),
                    )
                    .into_element()
                },
            )
            .into_element(),
        );
    }

    let st_single = st.clone();
    let st_all = st.clone();
    let st_split = st.clone();
    let st_uni = st.clone();
    right_tools.extend([
        k::toggle_btn(
            "单文件",
            move || !all_sig.get(),
            &format!("{prefix}diff-single"),
            move || {
                st_single.dispatch(DesktopIntent::SetDiffShowAll {
                    target,
                    show_all: false,
                });
            },
        )
        .into_element(),
        k::toggle_btn(
            "全量 Patch",
            move || all_sig.get(),
            &format!("{prefix}diff-all"),
            move || {
                st_all.dispatch(DesktopIntent::SetDiffShowAll {
                    target,
                    show_all: true,
                });
            },
        )
        .into_element(),
        k::toggle_btn(
            "Split",
            move || layout_sig.get() == "split",
            &format!("{prefix}diff-split"),
            move || {
                st_split.dispatch(DesktopIntent::SetDiffLayout {
                    target,
                    layout: "split".to_string(),
                });
            },
        )
        .into_element(),
        k::toggle_btn(
            "Unified",
            move || layout_sig.get() == "unified",
            &format!("{prefix}diff-unified"),
            move || {
                st_uni.dispatch(DesktopIntent::SetDiffLayout {
                    target,
                    layout: "unified".to_string(),
                });
            },
        )
        .into_element(),
        k::btn_small(
            "展开全部",
            k::BtnKind::Ghost,
            &format!("{prefix}diff-expand-all"),
            move || {
                if let Some(api) = cref_exp.api::<DiffViewApi>() {
                    api.expand_all();
                }
            },
        )
        .into_element(),
        k::btn_small(
            "折叠全部",
            k::BtnKind::Ghost,
            &format!("{prefix}diff-collapse-all"),
            move || {
                if let Some(api) = cref_col.api::<DiffViewApi>() {
                    api.collapse_all();
                }
            },
        )
        .into_element(),
    ]);

    {
        let cb = on_refresh.clone();
        right_tools.push(
            k::btn_small_loading(
                "刷新",
                "刷新中…",
                loading_sig,
                k::BtnKind::Secondary,
                &format!("{prefix}btn-refresh-diff"),
                move || {
                    cb();
                },
            )
            .into_element(),
        );
    }
    if let Some(win_fn) = on_open_window {
        let st_w = st.clone();
        right_tools.push(
            k::btn_small(
                "独立窗口 ↗",
                k::BtnKind::Secondary,
                &format!("{prefix}btn-diff-window"),
                move || {
                    win_fn(st_w.clone());
                },
            )
            .into_element(),
        );
    }

    let toolbar = card()
        .rounded(px(12.0))
        .px(px(12.0))
        .py(px(8.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .flex_shrink(1.0)
                .child(
                    text(move || k::sh(format!("{} 个文件", files_sig.get().len())))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t::text())
                        .flex_none(),
                )
                .child(
                    text(move || k::sh(summary_sig.get()))
                        .text_size(px(11.0))
                        .text_color(t::text_muted())
                        .number_of_lines(1),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .children(right_tools),
        );

    let st_rows = st.clone();
    let st_all_row = st.clone();
    let prefix_rows = prefix.clone();
    let file_list = scroll().w_full().h_full().child(
        view()
            .flex_col()
            .gap(px(3.0))
            .p(px(6.0))
            .child(
                k::interactive_row("", move || {
                    st_all_row.dispatch(DesktopIntent::SetDiffShowAll {
                        target,
                        show_all: true,
                    });
                })
                .w_full()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .selected(move || all_sig.get())
                .bg(move || {
                    if all_sig.get() {
                        t::seg_active()
                    } else {
                        t::hover_tint(0.0)
                    }
                })
                .child(k::text_label("全部改动 (Patch)", 11.8, t::text_sec())),
            )
            .child(each(
                move || files_sig.get().as_ref().clone(),
                |f: &Arc<DiffFileEntry>| f.path.clone(),
                move |item: ReadSignal<Arc<DiffFileEntry>>, idx: ReadSignal<usize>| -> AnyElement {
                    file_row(
                        item,
                        idx,
                        sel_sig,
                        all_sig,
                        target,
                        st_rows.clone(),
                        &prefix_rows,
                        interactive,
                    )
                    .into_element()
                },
            )),
    );

    let list_width = if interactive { 256.0 } else { 228.0 };
    let st_hunk_outer = st.clone();
    let prefix_hunk_outer = prefix.clone();
    let st_drawer_open = st.clone();
    let st_drawer = st.clone();
    let prefix_drawer = prefix.clone();
    let prefix_list = prefix.clone();
    let prefix_load = prefix.clone();
    let prefix_err = prefix.clone();
    let empty_title_s = empty_title.to_string();
    let empty_subtitle_s = empty_subtitle.to_string();
    let on_refresh_err = on_refresh.clone();
    let file_list_slot = std::rc::Rc::new(std::cell::RefCell::new(Some(file_list)));

    let diff_card_body = view()
        .flex_1()
        .w_full()
        .h_full()
        .flex_col()
        .child(when(
            move || loading_sig.get(),
            move || {
                k::loading_state("正在加载文件差异…", &format!("{prefix_load}diff-loading"))
                    .into_element()
            },
        ))
        .child(when(
            move || !loading_sig.get() && !error_sig.get().is_empty(),
            move || {
                let cb = on_refresh_err.clone();
                k::error_state(
                    "加载差异失败",
                    error_sig.get(),
                    "重试",
                    &format!("{prefix_err}btn-retry-diff"),
                    move || cb(),
                )
                .into_element()
            },
        ))
        .child(when(
            move || !loading_sig.get() && error_sig.get().is_empty() && files_sig.get().is_empty(),
            move || k::empty_state("", &empty_title_s, &empty_subtitle_s).into_element(),
        ))
        .child(when(
            move || !loading_sig.get() && error_sig.get().is_empty() && !files_sig.get().is_empty(),
            move || {
                let old_c = move || -> Option<SharedString> {
                    if all_sig.get() {
                        return None;
                    }
                    selected_diff_file(files_sig, sel_sig).map(|f| k::sh(f.old_content.as_str()))
                };
                let new_c = move || -> Option<SharedString> {
                    if all_sig.get() {
                        return None;
                    }
                    selected_diff_file(files_sig, sel_sig).map(|f| k::sh(f.new_content.as_str()))
                };
                let patch_c = move || -> Option<SharedString> {
                    if all_sig.get() {
                        k::some_sh(patch_sig.get().as_str())
                    } else {
                        None
                    }
                };
                let lang_c = move || -> Option<SharedString> {
                    if all_sig.get() {
                        return None;
                    }
                    selected_diff_file(files_sig, sel_sig)
                        .map(|f| k::sh(language_for_path(&f.path)))
                };
                let layout_c = move || {
                    if layout_sig.get() == "unified" {
                        DiffLayout::Unified
                    } else {
                        DiffLayout::Split
                    }
                };
                let dv = diff_view()
                    .w_full()
                    .h_full()
                    .old_value(old_c)
                    .new_value(new_c)
                    .patch(patch_c)
                    .language(lang_c)
                    .layout(layout_c)
                    .component_ref(&cref)
                    .when(interactive, |d| {
                        let st_hunk = st_hunk_outer.clone();
                        let prefix_hunk = prefix_hunk_outer.clone();
                        let cref_hunk = cref;
                        d.render_hunk_actions(move |hunk: &DiffHunk| {
                            let hunk = *hunk;
                            let Some(f) = resolve_hunk_file(
                                files_sig, sel_sig, all_sig, cref_hunk, hunk.file,
                            ) else {
                                return view().into_element();
                            };
                            let header = format_hunk_header(
                                hunk.old_start,
                                hunk.old_lines,
                                hunk.new_start,
                                hunk.new_lines,
                            );
                            let Some(patch) = build_single_hunk_patch(
                                &f.path,
                                &f.old_content,
                                &f.new_content,
                                hunk.old_start,
                                hunk.old_lines,
                                hunk.new_start,
                                hunk.new_lines,
                                3,
                            ) else {
                                return view().into_element();
                            };
                            hunk_action_bar(
                                &f,
                                hunk.index,
                                header,
                                patch,
                                st_hunk.clone(),
                                &prefix_hunk,
                            )
                            .into_element()
                        })
                    })
                    .test_id("nsh-diff-view");

                scroll()
                    .horizontal()
                    .flex_1()
                    .w_full()
                    .h_full()
                    .child(view().min_w(px(640.0)).w_full().h_full().child(dv))
                    .into_element()
            },
        ));

    let st_list = st.clone();
    let st_fb_cond = st.clone();
    let st_fb_body = st.clone();
    let prefix_fb = prefix.clone();
    let mut root = view()
        .relative()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(10.0))
        .child(toolbar)
        .child(when(
            move || interactive && st_fb_cond.diff_apply_feedback().get().is_some(),
            move || apply_feedback_banner(st_fb_body.clone(), &prefix_fb).into_element(),
        ))
        .child(
            view()
                .flex_1()
                .h_full()
                .flex_row()
                .gap(px(10.0))
                .child(when(
                    move || file_list_open.is_open(),
                    move || {
                        let st_rows2 = st_list.clone();
                        let st_all_row2 = st_list.clone();
                        let prefix_rows2 = prefix_list.clone();
                        let fl = file_list_slot.borrow_mut().take().unwrap_or_else(|| {
                            scroll().w_full().h_full().child(
                                view()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .p(px(6.0))
                                    .child(
                                        k::interactive_row("", move || {
                                            st_all_row2.dispatch(DesktopIntent::SetDiffShowAll {
                                                target,
                                                show_all: true,
                                            });
                                        })
                                            .w_full()
                                            .px(px(8.0))
                                            .py(px(6.0))
                                            .rounded(px(8.0))
                                            .selected(move || all_sig.get())
                                            .bg(move || {
                                                if all_sig.get() {
                                                    t::seg_active()
                                                } else {
                                                    t::hover_tint(0.0)
                                                }
                                            })
                                            .child(k::text_label(
                                                "全部改动 (Patch)",
                                                11.8,
                                                t::text_sec(),
                                            )),
                                    )
                                    .child(each(
                                        move || files_sig.get().as_ref().clone(),
                                        |f: &Arc<DiffFileEntry>| f.path.clone(),
                                        move |item: ReadSignal<Arc<DiffFileEntry>>,
                                              idx: ReadSignal<usize>|
                                              -> AnyElement {
                                            file_row(
                                                item,
                                                idx,
                                                sel_sig,
                                                all_sig,
                                                target,
                                                st_rows2.clone(),
                                                &prefix_rows2,
                                                interactive,
                                            )
                                            .into_element()
                                        },
                                    )),
                            )
                        });
                        card()
                            .w(px(list_width))
                            .min_w(px(list_width))
                            .h_full()
                            .overflow_hidden()
                            .test_id(&format!("{prefix_list}diff-file-list"))
                            .child(fl)
                            .into_element()
                    },
                ))
                .child(
                    card()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .overflow_hidden()
                        .child(diff_card_body),
                )
                .when(interactive, move |v| {
                    v.child(when(
                        move || st_drawer_open.diff_review_open().get(),
                        move || {
                            review_drawer(
                                st_drawer.clone(),
                                files_sig,
                                sel_sig,
                                all_sig,
                                &prefix_drawer,
                            )
                            .into_element()
                        },
                    ))
                }),
        );

    if interactive {
        root = root.child(discard_confirm_modal(st, &prefix));
    }
    root
}

fn apply_feedback_banner(st: Store, id_prefix: &str) -> View {
    let st_msg = st.clone();
    let st_act_lbl = st.clone();
    let st_act_click = st.clone();
    let st_dismiss = st.clone();
    let st_tone_border = st.clone();
    let st_tone_text = st.clone();
    let prefix = id_prefix.to_string();

    view()
        .w_full()
        .px(px(12.0))
        .py(px(7.0))
        .rounded(px(9.0))
        .bg(t::card_alt())
        .border(px(1.0))
        .border_color(move || match st_tone_border.diff_apply_feedback().get() {
            Some(ApplyToBaseFeedback::Success { .. }) => t::ok(),
            _ => t::bad(),
        })
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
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
            .text_size(px(11.8))
            .text_color(move || match st_tone_text.diff_apply_feedback().get() {
                Some(ApplyToBaseFeedback::Success { .. }) => t::ok(),
                _ => t::bad(),
            })
            .flex_shrink(1.0),
        )
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .gap(px(6.0))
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
                    .px(px(8.0))
                    .py(px(3.5))
                    .rounded(px(6.0))
                    .bg(t::btn_sec())
                    .hover(|s| s.bg(t::btn_sec_hover()))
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
                        .text_size(px(11.2))
                        .text_color(t::accent_soft()),
                    ),
                )
                .child(k::icon_button(
                    Some(k::icon_glyph("×", t::text_sec(), 12.5).into_element()),
                    "关闭",
                    "关闭应用状态提示",
                    k::BtnKind::Ghost,
                    &format!("{prefix}btn-apply-dismiss"),
                    move || st_dismiss.clear_apply_feedback(),
                )),
        )
}

#[allow(clippy::too_many_arguments)]
fn file_row(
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
    .gap(px(3.0))
    .rounded(px(6.0))
    .selected(move || !all_sig.get() && sel_sig.get() == idx.get())
    .child(
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(4.0))
            .child(
                text(move || {
                    let f = item.get();
                    k::sh(f.path.rsplit('/').next().unwrap_or(&f.path))
                })
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t::text())
                .flex_1()
                .number_of_lines(1),
            )
            .when(interactive, move |v| {
                v.child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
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
                .text_size(px(10.0))
                .text_color(t::text_muted())
                .number_of_lines(1),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        text(move || k::sh(format!("+{}", item.get().additions)))
                            .text_size(px(10.0))
                            .font_family("Menlo, monospace")
                            .text_color(t::ok()),
                    )
                    .child(
                        text(move || k::sh(format!("-{}", item.get().deletions)))
                            .text_size(px(10.0))
                            .font_family("Menlo, monospace")
                            .text_color(t::bad()),
                    ),
            ),
    );

    let mut row = view()
        .flex_col()
        .gap(px(4.0))
        .px(px(8.0))
        .py(px(7.0))
        .rounded(px(8.0))
        .bg(move || {
            if !all_sig.get() && sel_sig.get() == idx.get() {
                t::seg_active()
            } else {
                t::hover_tint(0.0)
            }
        })
        .hover(|s| s.bg(t::hover_tint(0.04)))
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
                .gap(px(6.0))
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
        .px(px(5.0))
        .py(px(1.0))
        .rounded_full()
        .bg(move || t::tone_bg(&tone_bg))
        .flex_none()
        .child(
            text(label.to_string())
                .text_size(px(9.2))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || t::tone_color(&tone_fg))
                .number_of_lines(1),
        )
}

fn row_action_btn(
    label: &str,
    tone: &str,
    test_id: &str,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let tone_bg = tone.to_string();
    let tone_fg = tone.to_string();
    nsh_base::button()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .bg(move || t::tone_bg(&tone_bg))
        .hover(|s| s.opacity(0.85))
        .focus_visible(|s| {
            s.ring(px(2.0))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .on_press(on_press)
        .test_id(test_id)
        .child(
            text(label.to_string())
                .text_size(px(9.8))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || t::tone_color(&tone_fg))
                .number_of_lines(1),
        )
}

fn resolve_hunk_file(
    files_sig: ReadSignal<Arc<Vec<Arc<DiffFileEntry>>>>,
    sel_sig: ReadSignal<usize>,
    all_sig: ReadSignal<bool>,
    cref: ComponentRef<DiffView>,
    file_index: u32,
) -> Option<Arc<DiffFileEntry>> {
    if !all_sig.get() {
        return selected_diff_file(files_sig, sel_sig);
    }
    let patch_files = cref.api::<DiffViewApi>()?.files();
    let target_path = patch_files.get(file_index as usize)?.path.as_str();
    let files = files_sig.get();
    files.iter().find(|f| f.path == target_path).cloned()
}

fn hunk_action_bar(
    file: &DiffFileEntry,
    hunk_index: u32,
    header: String,
    patch: String,
    st: Store,
    prefix: &str,
) -> View {
    let mut bar = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(5.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(t::seg_active())
        .border_1()
        .border_color(t::border())
        .test_id(&format!("{prefix}hunk-actions-{hunk_index}"));

    if !file.staged || file.unstaged {
        let st_s = st.clone();
        let st_op = st.clone();
        let path_s = file.path.clone();
        let patch_s = patch.clone();
        bar = bar.child(
            row_action_btn(
                "暂存块",
                "ok",
                &format!("{prefix}hunk-stage-{hunk_index}"),
                move || st_s.stage_diff_hunk(&path_s, &patch_s),
            )
            .opacity(move || {
                if st_op.diff_mutating().get() {
                    0.45_f32
                } else {
                    1.0_f32
                }
            }),
        );
    }

    if file.staged {
        let st_u = st.clone();
        let st_op = st.clone();
        let path_u = file.path.clone();
        let patch_u = patch.clone();
        bar = bar.child(
            row_action_btn(
                "取消暂存块",
                "muted",
                &format!("{prefix}hunk-unstage-{hunk_index}"),
                move || st_u.unstage_diff_hunk(&path_u, &patch_u),
            )
            .opacity(move || {
                if st_op.diff_mutating().get() {
                    0.45_f32
                } else {
                    1.0_f32
                }
            }),
        );
    }

    let st_d = st.clone();
    let st_op = st;
    let path_d = file.path.clone();
    bar = bar.child(
        row_action_btn(
            "丢弃块",
            "bad",
            &format!("{prefix}hunk-discard-{hunk_index}"),
            move || st_d.request_discard_diff_hunk(&path_d, &header, &patch),
        )
        .opacity(move || {
            if st_op.diff_mutating().get() {
                0.45_f32
            } else {
                1.0_f32
            }
        }),
    );

    bar
}
fn discard_confirm_modal(st: Store, prefix: &str) -> AnyElement {
    let st_open = st.clone();
    let st_dismiss = st.clone();
    let st_body = st.clone();
    let prefix_s = prefix.to_string();
    k::modal_card(
        move || !st_open.diff_discard_target().get().is_empty(),
        &format!("{prefix_s}discard-confirm-modal"),
        440.0,
        280.0,
        move || st_dismiss.cancel_discard_diff_file(),
        move || {
            let st_path = st_body.clone();
            let st_hdr_vis = st_body.clone();
            let st_hdr = st_body.clone();
            let st_untr = st_body.clone();
            let st_is_hunk = st_body.clone();
            let st_cancel = st_body.clone();
            let st_cancel_x = st_body.clone();
            let st_confirm = st_body.clone();
            let p_x = prefix_s.clone();
            let p_c = prefix_s.clone();
            let p_ok = prefix_s.clone();
            let is_hunk = !st_body.diff_discard_hunk_header().get().is_empty();
            let modal_title = if is_hunk {
                "确认丢弃代码块改动"
            } else {
                "确认丢弃文件改动"
            };
            let modal_subtitle = if is_hunk {
                "此操作将仅撤销该代码块在工作区的未提交修改，且不可恢复"
            } else {
                "此操作将撤销未提交的工作区修改，且不可恢复"
            };
            view()
                .flex_col()
                .child(k::modal_header(
                    modal_title,
                    modal_subtitle,
                    move || st_cancel_x.cancel_discard_diff_file(),
                    &format!("{p_x}btn-discard-close"),
                ))
                .child(
                    view()
                        .flex_col()
                        .gap(px(10.0))
                        .px(px(22.0))
                        .py(px(16.0))
                        .child(
                            k::well()
                                .px(px(10.0))
                                .py(px(8.0))
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    text(move || k::sh(st_path.diff_discard_target().get()))
                                        .text_size(px(12.0))
                                        .font_family("SF Mono, Menlo, monospace")
                                        .text_color(t::text()),
                                )
                                .child(when(
                                    move || {
                                        !st_hdr_vis.diff_discard_hunk_header().get().is_empty()
                                    },
                                    move || {
                                        let st_h = st_hdr.clone();
                                        text(move || {
                                            k::sh(st_h.diff_discard_hunk_header().get())
                                        })
                                        .text_size(px(11.0))
                                        .font_family("SF Mono, Menlo, monospace")
                                        .text_color(t::accent_soft())
                                        .into_element()
                                    },
                                )),
                        )
                        .child(k::text_label_dyn(
                            move || {
                                if !st_is_hunk.diff_discard_hunk_header().get().is_empty() {
                                    k::sh("确认后将仅撤销该代码块在工作区的修改，同文件其他代码块不受影响。")
                                } else if st_untr.diff_discard_untracked().get() {
                                    k::sh("该文件为未跟踪新文件，确认后将从磁盘永久删除。")
                                } else {
                                    k::sh("确认后将恢复为 HEAD 版本内容，未提交改动将丢失。")
                                }
                            },
                            12.0,
                            t::text_sec(),
                        ))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_end()
                                .gap(px(8.0))
                                .pt(px(4.0))
                                .child(k::btn_small(
                                    "取消",
                                    k::BtnKind::Secondary,
                                    &format!("{p_c}btn-discard-cancel"),
                                    move || st_cancel.cancel_discard_diff_file(),
                                ))
                                .child(k::btn_small(
                                    "确认丢弃",
                                    k::BtnKind::Danger,
                                    &format!("{p_ok}btn-discard-confirm"),
                                    move || st_confirm.confirm_discard_diff_file(),
                                )),
                        ),
                )
                .into_element()
        },
    )
}

fn review_drawer(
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
        .w(px(312.0))
        .min_w(px(312.0))
        .h_full()
        .p(px(12.0))
        .flex_col()
        .gap(px(8.0))
        .overflow_hidden()
        .test_id(&format!("{prefix_s}review-drawer"))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(k::heading("Diff 评审批注", 13.0))
                        .child(k::pill(
                            move || {
                                k::sh(format!("{} 条", st_count.diff_review_queue().get().len()))
                            },
                            "accent",
                        )),
                )
                .child(k::icon_button(
                    Some(k::icon_glyph("✕", t::text_sec(), 12.5).into_element()),
                    "关闭",
                    "关闭 Diff 评审批注",
                    k::BtnKind::Ghost,
                    &format!("{prefix_s}btn-close-review"),
                    move || st_close.dispatch(DesktopIntent::CloseDiffReview),
                )),
        )
        .child(
            k::well().px(px(9.0)).py(px(6.0)).child(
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
                .text_size(px(11.0))
                .font_family("SF Mono, Menlo, monospace")
                .text_color(t::accent_soft())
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
                .gap(px(6.0))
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
                        .gap(px(6.0))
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
                                    .gap(px(4.0))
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
        .child(
            scroll()
                .flex_1()
                .w_full()
                .child(view().flex_col().gap(px(6.0)).child(each(
                    move || st_list.diff_review_queue().get(),
                    |c: &DiffReviewComment| c.id.clone(),
                    move |item: ReadSignal<DiffReviewComment>,
                          idx: ReadSignal<usize>|
                          -> AnyElement {
                        let st_r = st_rem.clone();
                        let cid = item.get().id;
                        let rem_tid = format!("{p_rem}btn-remove-review-{}", idx.get());
                        k::flat_card()
                            .p(px(8.0))
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(4.0))
                                    .child(
                                        text(move || {
                                            let c = item.get();
                                            if c.line_range.is_empty() {
                                                k::sh(c.path)
                                            } else {
                                                k::sh(format!("{}:{}", c.path, c.line_range))
                                            }
                                        })
                                        .text_size(px(10.5))
                                        .font_family("SF Mono, Menlo, monospace")
                                        .text_color(t::accent_soft())
                                        .flex_1()
                                        .number_of_lines(1),
                                    )
                                    .child(
                                        k::icon_button(
                                            Some(
                                                k::icon_glyph("✕", t::text_sec(), 11.5)
                                                    .into_element(),
                                            ),
                                            "",
                                            "移除该条评审意见",
                                            k::BtnKind::Ghost,
                                            &rem_tid,
                                            move || st_r.remove_diff_review_comment(&cid),
                                        )
                                        .px(px(6.0))
                                        .py(px(3.0)),
                                    ),
                            )
                            .child(
                                text(move || k::sh(item.get().body))
                                    .text_size(px(11.5))
                                    .text_color(t::text_sec()),
                            )
                            .into_element()
                    },
                ))),
        )
}

pub fn language_for_path(path: &str) -> String {
    match path
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "rs" => "rust",
        "go" => "go",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "py" => "python",
        "swift" => "swift",
        "kt" | "kts" => "kotlin",
        "java" => "java",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" => "cpp",
        "m" | "mm" => "objective-c",
        "sh" | "bash" | "zsh" => "bash",
        "json" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "md" | "markdown" => "markdown",
        "html" => "html",
        "css" | "scss" => "css",
        "sql" => "sql",
        "xml" => "xml",
        "rb" => "ruby",
        "lua" => "lua",
        _ => "text",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_diff_file_shares_arc_without_cloning_unselected_buffers() {
        let mut raw_files = Vec::new();
        for i in 0..50 {
            raw_files.push(Arc::new(DiffFileEntry {
                path: format!("src/module_{i}.rs"),
                old_path: None,
                old_content: "a".repeat(8192),
                new_content: "b".repeat(8192),
                additions: i as i64,
                deletions: 1,
                status: "modified".to_string(),
                staged: false,
                unstaged: true,
            }));
        }
        let shared = Arc::new(raw_files);

        for target in [0usize, 25, 49, 12] {
            let picked = select_diff_file_from_arc(&shared, target).expect("selected file");
            assert!(
                Arc::ptr_eq(&picked, &shared[target]),
                "selected file must share exact Arc allocation without cloning"
            );
            for (idx, entry) in shared.iter().enumerate() {
                if idx != target {
                    assert_eq!(
                        Arc::strong_count(entry),
                        1,
                        "unselected file #{idx} must never be cloned on selection"
                    );
                }
            }
        }
    }
}
