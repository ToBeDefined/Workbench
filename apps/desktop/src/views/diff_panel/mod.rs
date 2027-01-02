use crate::state::{DesktopIntent, DiffTarget, Store};
use crate::theme as t;
use crate::types::DiffFileEntry;
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_base::{DiffHunk, DiffLayout, DiffView, DiffViewApi, diff_view};
use nsh_core::prelude::*;
use std::sync::Arc;
use workstation_desktop_core::{build_single_hunk_patch, format_hunk_header};

mod file_list;
mod hunk_actions;
mod review_drawer;

use file_list::{apply_feedback_banner, file_row};
use hunk_actions::{discard_confirm_modal, hunk_action_bar, resolve_hunk_file};
use review_drawer::review_drawer;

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
