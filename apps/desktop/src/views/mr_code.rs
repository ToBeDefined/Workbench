use crate::state::Store;
use crate::theme as t;
use crate::types::{GitLabProject, MRItem, RepoEntry};
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_base::{MarkdownOptions, editor, text_view};
use nsh_core::prelude::*;

pub fn mr_view(st: Store) -> View {
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(10.0))
        .child(mr_header(st.clone()))
        .child(mr_search_projects_row(st.clone()))
        .child(mr_body(st))
}

fn mr_header(st: Store) -> View {
    let st_load = st.clone();
    let st_draft = st.clone();
    let st_state = st.clone();
    let st_cfg = st.clone();
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_col()
                .gap(px(3.0))
                .child(k::heading("GitLab Merge Requests", 15.0))
                .child(k::text_label_dyn(
                    move || {
                        let c = st_cfg.gitlab_config.get();
                        k::sh(format!(
                            "{} · Token: {}（{}）",
                            c.base_url,
                            if c.has_token {
                                "已配置"
                            } else {
                                "未配置"
                            },
                            c.token_source
                        ))
                    },
                    11.2,
                    t::text_muted(),
                )),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    k::labeled_text_field_inline(
                        "项目",
                        st.mr_project_id,
                        "ID 或 group/name",
                        "input-mr-project",
                        34.0,
                    )
                    .w(px(236.0)),
                )
                .child(k::select_pills(
                    crate::ui_copy::MR_STATE_FILTERS,
                    st.mr_state_filter,
                    move |v| {
                        st_state.mr_state_filter.set(v);
                        if !st_state.mr_project_id.get().trim().is_empty() {
                            st_state.load_gitlab_mrs();
                        }
                    },
                    "mr-state-",
                ))
                .child(k::btn_loading(
                    "加载 MR",
                    "加载中…",
                    st.mr_loading,
                    k::BtnKind::Primary,
                    "btn-load-mrs",
                    move || st_load.load_gitlab_mrs(),
                ))
                .child(k::btn_small(
                    "创建 Draft MR",
                    k::BtnKind::Secondary,
                    "btn-open-draft-mr",
                    move || st_draft.open_draft_mr(),
                )),
        )
}

fn mr_search_projects_row(st: Store) -> View {
    let st_search = st.clone();
    let st_chips = st.clone();
    view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            k::labeled_text_field_inline(
                "搜索项目",
                st.mr_search,
                "输入项目名关键词…",
                "input-mr-search",
                32.0,
            )
            .w(px(330.0))
            .flex_none(),
        )
        .child(
            k::btn_small_loading(
                "搜索项目",
                "搜索中…",
                st.mr_loading,
                k::BtnKind::Secondary,
                "btn-search-projects",
                move || {
                    st_search.search_gitlab_projects();
                },
            )
            .flex_none(),
        )
        .child(
            scroll()
                .horizontal()
                .flex_1()
                .min_w(px(0.0))
                .test_id("mr-project-chips-scroll")
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(each_project_chips(st_chips)),
                ),
        )
}

fn each_project_chips(st: Store) -> AnyElement {
    let st_items = st.clone();
    each(
        move || st_items.mr_projects.get(),
        |p: &GitLabProject| p.id.to_string(),
        move |item: ReadSignal<GitLabProject>, _| -> AnyElement {
            let st_press = st.clone();
            let p = item.get();
            let pid = p.id.to_string();
            let label = format!("{} ({})", p.path_with_namespace, p.id);
            k::interactive_row("", move || {
                st_press.mr_project_id.set(pid.clone());
                st_press.load_gitlab_mrs();
            })
            .flex_none()
            .flex_row()
            .items_center()
            .min_h(px(k::MIN_POINTER_TARGET_PX))
            .min_w(px(k::MIN_POINTER_TARGET_PX))
            .px(px(9.0))
            .py(px(4.0))
            .rounded_full()
            .bg(t::card_alt())
            .hover(|s| s.bg(t::muted()))
            .child(k::text_label(label, 10.8, t::accent_soft()))
            .into_element()
        },
    )
    .into_element()
}

fn mr_body(st: Store) -> View {
    let st_list = st.clone();
    let st_empty = st.clone();
    let st_rows = st.clone();
    view()
        .flex_1()
        .h_full()
        .flex_row()
        .gap(px(10.0))
        .child(
            card().w(px(310.0)).min_w(px(310.0)).h_full().child(
                scroll().w_full().h_full().child(
                    view()
                        .flex_col()
                        .gap(px(6.0))
                        .p(px(8.0))
                        .child(when(
                            move || !st_empty.mr_loading.get() && st_empty.mr_list.get().is_empty(),
                            || {
                                k::empty_state(
                                    "",
                                    "暂无 MR 记录",
                                    "输入项目 ID 后点击「加载 MR」，或搜索 GitLab 项目",
                                )
                                .into_element()
                            },
                        ))
                        .child(each(
                            move || st_list.mr_list.get(),
                            |m: &MRItem| m.iid.to_string(),
                            move |item: ReadSignal<MRItem>, _| -> AnyElement {
                                mr_list_row(st_rows.clone(), &item.get()).into_element()
                            },
                        )),
                ),
            ),
        )
        .child(mr_detail_diff(st))
}

fn mr_list_row(st: Store, m: &MRItem) -> nsh_base::ButtonElement {
    let st_bg = st.clone();
    let st_sel = st.clone();
    let iid = m.iid;
    k::interactive_row("", move || st.select_mr(iid))
        .w_full()
        .p(px(10.0))
        .rounded(px(10.0))
        .selected(move || st_sel.mr_sel.get() == iid)
        .bg(move || {
            if st_bg.mr_sel.get() == iid {
                t::seg_active()
            } else {
                t::hover_tint(0.0)
            }
        })
        .hover(|s| s.bg(t::hover_tint(0.04)))
        .flex_col()
        .gap(px(4.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(k::pill(format!("!{}", m.iid), "accent"))
                .when(m.draft, |v| v.child(k::pill("草稿", "warn")))
                .child(k::pill(
                    crate::ui_copy::mr_state_label(&m.state),
                    crate::ui_copy::mr_state_tone(&m.state),
                )),
        )
        .child(k::text_label(m.title.clone(), 12.2, t::text()))
        .child(k::mono_label(
            format!("{} → {}", m.source_branch, m.target_branch),
            10.2,
            t::text_muted(),
        ))
}

fn mr_detail_diff(st: Store) -> View {
    let st_title = st.clone();
    let st_desc = st.clone();
    let st_open_url = st.clone();
    let st_open_dis = st.clone();
    let st_open_op = st.clone();
    let st_ref = st.clone();

    let detail_card = card()
        .max_h(px(160.0))
        .p(px(12.0))
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(move || k::sh(st_title.mr_detail.get().title))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t::text())
                        .flex_1()
                        .number_of_lines(1),
                )
                .child(
                    k::btn_small(
                        "在浏览器打开",
                        k::BtnKind::Secondary,
                        "btn-open-mr-url",
                        move || {
                            let u = st_open_url.mr_detail.get().web_url;
                            if !u.trim().is_empty() {
                                spawn(async move {
                                    let _ = open_url(u).await;
                                });
                            }
                        },
                    )
                    .disabled(move || st_open_dis.mr_detail.get().web_url.trim().is_empty())
                    .opacity(move || {
                        if st_open_op.mr_detail.get().web_url.trim().is_empty() {
                            0.45_f32
                        } else {
                            1.0_f32
                        }
                    }),
                ),
        )
        .child(
            scroll().max_h(px(90.0)).child(
                text_view()
                    .w_full()
                    .markdown(move || k::some_sh(st_desc.mr_detail.get().description))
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
        .gap(px(10.0))
        .child(detail_card)
        .child(
            view()
                .flex_1()
                .h_full()
                .child(super::diff_panel::diff_panel(
                    st.mr_files,
                    st.mr_patch,
                    st.mr_summary,
                    st.mr_diff_sel,
                    st.mr_all_files,
                    st.mr_diff_layout,
                    st.mr_diff_loading,
                    st.mr_diff_error,
                    "该 Merge Request 暂无文件差异",
                    "选择左侧 Merge Request 或点击刷新以加载远端代码变更",
                    move || {
                        let iid = st_ref.mr_sel.get();
                        if iid != 0 {
                            st_ref.select_mr(iid);
                        } else {
                            st_ref.load_gitlab_mrs();
                        }
                    },
                    None,
                    st,
                    "mr-",
                    false,
                )),
        )
}

pub fn code_view(st: Store) -> View {
    let st_open = st.clone();
    let st_default = st.clone();
    let st_path = st.clone();
    let st_path_toggle = st.clone();
    let st_path_target = st.clone();

    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(k::heading(
                    "代码浏览（语法高亮编辑器 · LSP 只读视图）",
                    15.0,
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(super::task_workspace::path_launcher_control(
                            st_path,
                            st.code_path_menu_open,
                            move || st_path_toggle.toggle_code_path_menu(),
                            move || st_path_target.active_code_target_path(),
                            "code-",
                            44,
                        ))
                        .child(k::btn_small_loading(
                            "打开当前任务目录",
                            "加载中…",
                            st.code_loading,
                            k::BtnKind::Secondary,
                            "btn-code-task-cwd",
                            move || {
                                st_default.open_code_root("");
                            },
                        )),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    k::labeled_text_field_inline(
                        "工程根目录",
                        st.code_root_input,
                        "/Users/you/Git/project",
                        "input-code-root",
                        34.0,
                    )
                    .flex_1(),
                )
                .child(k::btn_loading(
                    "打开工程",
                    "加载中…",
                    st.code_loading,
                    k::BtnKind::Primary,
                    "btn-code-open-root",
                    move || {
                        let p = st_open.code_root_input.get();
                        st_open.open_code_root(&p);
                    },
                )),
        )
        .child(code_breadcrumb(st.clone()))
        .child(
            view()
                .flex_1()
                .h_full()
                .flex_row()
                .gap(px(10.0))
                .child(code_tree_pane(st.clone()))
                .child(code_file_pane(st)),
        )
}

fn code_breadcrumb(st: Store) -> View {
    let st_up = st.clone();
    let st_crumb = st.clone();
    view()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(k::btn_small(
            "↑ 上一级",
            k::BtnKind::Secondary,
            "btn-code-up",
            move || {
                let sub = st_up.code_subdir.get();
                if sub.is_empty() {
                    return;
                }
                let parent = sub
                    .rsplit_once('/')
                    .map(|(p, _)| p.to_string())
                    .unwrap_or_default();
                st_up.load_code_tree(&parent);
            },
        ))
        .child(
            text(move || {
                let sub = st_crumb.code_subdir.get();
                k::sh(if sub.is_empty() {
                    "/ (仓库根目录)".to_string()
                } else {
                    format!("/ {sub}")
                })
            })
            .text_size(px(12.0))
            .font_family("Menlo, monospace")
            .text_color(t::accent_soft()),
        )
}

fn code_tree_pane(st: Store) -> View {
    let st_list = st.clone();
    let st_empty = st.clone();
    card().w(px(300.0)).min_w(px(300.0)).h_full().child(
        scroll().w_full().h_full().child(
            view()
                .flex_col()
                .gap(px(2.0))
                .p(px(8.0))
                .child(when(
                    move || !st_empty.code_loading.get() && st_empty.code_entries.get().is_empty(),
                    || {
                        k::empty_state(
                            "",
                            "暂无文件列表",
                            "输入工程路径并点击「打开工程」，或点击「打开当前任务目录」",
                        )
                        .into_element()
                    },
                ))
                .child(each(
                    move || st_list.code_entries.get(),
                    |e: &RepoEntry| e.path.clone(),
                    {
                        let st_row = st.clone();
                        move |item: ReadSignal<RepoEntry>, _| -> AnyElement {
                            let e = item.get();
                            let icon = if e.is_dir { "▸" } else { "≡" };
                            k::interactive_row("", {
                                let st_c = st_row.clone();
                                let e_cl = e.clone();
                                move || st_c.enter_code_entry(&e_cl)
                            })
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(7.0))
                            .hover(|s| s.bg(t::hover_tint(0.05)))
                            .child(k::text_label(
                                icon.to_string(),
                                11.0,
                                if e.is_dir {
                                    t::accent_soft()
                                } else {
                                    t::text_muted()
                                },
                            ))
                            .child(k::text_label(
                                e.name.clone(),
                                12.0,
                                if e.is_dir { t::text() } else { t::text_sec() },
                            ))
                            .into_element()
                        }
                    },
                )),
        ),
    )
}

fn code_file_pane(st: Store) -> View {
    let st_path = st.code_sel_path;
    let st_content = st.code_file_content;
    let st_lang = st.code_sel_path;
    let st_info = st.code_file_info;
    let st_err = st.code_err;
    let st_err_txt = st.code_err;

    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(8.0))
        .child(
            card()
                .px(px(12.0))
                .py(px(8.0))
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(move || {
                        let p = st_path.get();
                        k::sh(if p.is_empty() {
                            "从左侧选择文件查看代码".to_string()
                        } else {
                            p
                        })
                    })
                    .text_size(px(12.0))
                    .font_family("Menlo, monospace")
                    .text_color(t::text()),
                )
                .child(
                    text(move || k::sh(st_info.get()))
                        .text_size(px(11.0))
                        .text_color(t::text_muted()),
                ),
        )
        .child(
            card()
                .flex_1()
                .h_full()
                .overflow_hidden()
                .child(when(
                    move || !st_err.get().is_empty(),
                    move || {
                        k::text_label_dyn(move || k::sh(st_err_txt.get()), 12.0, t::bad())
                            .into_element()
                    },
                ))
                .child(
                    editor()
                        .w_full()
                        .h_full()
                        .value(move || k::some_sh(st_content.get()))
                        .language(move || {
                            k::some_sh(super::diff_panel::language_for_path(&st_lang.get()))
                        })
                        .read_only(true)
                        .line_numbers(true)
                        .soft_wrap(false)
                        .font_size(px(12.0))
                        .line_height(px(18.0))
                        .test_id("code-file-editor"),
                ),
        )
}
