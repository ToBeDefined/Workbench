use crate::state::Store;
use crate::theme as t;
use crate::types::DiffFile;
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_base::{DiffLayout, DiffView, DiffViewApi, diff_view};
use nsh_core::prelude::*;

#[allow(clippy::too_many_arguments)]
pub fn diff_panel(
    files_sig: Signal<Vec<DiffFile>>,
    patch_sig: Signal<String>,
    summary_sig: Signal<String>,
    sel_sig: Signal<usize>,
    all_sig: Signal<bool>,
    layout_sig: Signal<String>,
    on_refresh: impl Fn() + 'static,
    on_open_window: Option<fn(Store)>,
    st: Store,
    id_prefix: &str,
) -> View {
    let cref = component_ref::<DiffView>();
    let cref_exp = cref;
    let cref_col = cref;
    let on_refresh = std::rc::Rc::new(on_refresh);

    let prefix = id_prefix.to_string();
    let mut right_tools: Vec<AnyElement> = vec![
        k::toggle_btn(
            "单文件",
            move || !all_sig.get(),
            &format!("{prefix}diff-single"),
            move || all_sig.set(false),
        )
        .into_element(),
        k::toggle_btn(
            "全量 Patch",
            move || all_sig.get(),
            &format!("{prefix}diff-all"),
            move || all_sig.set(true),
        )
        .into_element(),
        k::toggle_btn(
            "Split",
            move || layout_sig.get() == "split",
            &format!("{prefix}diff-split"),
            move || layout_sig.set("split".to_string()),
        )
        .into_element(),
        k::toggle_btn(
            "Unified",
            move || layout_sig.get() == "unified",
            &format!("{prefix}diff-unified"),
            move || layout_sig.set("unified".to_string()),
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
    ];

    {
        let cb = on_refresh.clone();
        right_tools.push(
            k::btn_small(
                "刷新",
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

    let file_list = scroll().w_full().h_full().child(
        view()
            .flex_col()
            .gap(px(3.0))
            .p(px(6.0))
            .child(
                k::interactive_row("", move || all_sig.set(true))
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
                move || files_sig.get(),
                |f: &DiffFile| f.path.clone(),
                move |item: ReadSignal<DiffFile>, idx: ReadSignal<usize>| -> AnyElement {
                    file_row(item, idx, sel_sig, all_sig).into_element()
                },
            )),
    );

    let old_c = move || -> Option<SharedString> {
        if all_sig.get() {
            return None;
        }
        let files = files_sig.get();
        let i = sel_sig.get().min(files.len().saturating_sub(1));
        files.get(i).map(|f| k::sh(f.old_content.clone()))
    };
    let new_c = move || -> Option<SharedString> {
        if all_sig.get() {
            return None;
        }
        let files = files_sig.get();
        let i = sel_sig.get().min(files.len().saturating_sub(1));
        files.get(i).map(|f| k::sh(f.new_content.clone()))
    };
    let patch_c = move || -> Option<SharedString> {
        if all_sig.get() {
            k::some_sh(patch_sig.get())
        } else {
            None
        }
    };
    let lang_c = move || -> Option<SharedString> {
        if all_sig.get() {
            return None;
        }
        let files = files_sig.get();
        let i = sel_sig.get().min(files.len().saturating_sub(1));
        files.get(i).map(|f| k::sh(language_for_path(&f.path)))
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
        .test_id("nsh-diff-view");

    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(10.0))
        .child(toolbar)
        .child(
            view()
                .flex_1()
                .h_full()
                .flex_row()
                .gap(px(10.0))
                .child(
                    card()
                        .w(px(228.0))
                        .min_w(px(228.0))
                        .h_full()
                        .overflow_hidden()
                        .child(file_list),
                )
                .child(card().flex_1().h_full().overflow_hidden().child(dv)),
        )
}

fn file_row(
    item: ReadSignal<DiffFile>,
    idx: ReadSignal<usize>,
    sel_sig: Signal<usize>,
    all_sig: Signal<bool>,
) -> nsh_base::ButtonElement {
    k::interactive_row("", move || {
        all_sig.set(false);
        sel_sig.set(idx.get());
    })
    .w_full()
    .flex_col()
    .gap(px(3.0))
    .px(px(8.0))
    .py(px(7.0))
    .rounded(px(8.0))
    .selected(move || !all_sig.get() && sel_sig.get() == idx.get())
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
        .child(
            text(move || {
                let p = item.get().path;
                k::sh(p.rsplit('/').next().unwrap_or(&p).to_string())
            })
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(t::text())
            .number_of_lines(1),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(move || {
                        let p = item.get().path;
                        let dir = p.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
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
