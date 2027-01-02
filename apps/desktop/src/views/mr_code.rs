use crate::state::Store;
use crate::theme as t;
use crate::types::{GitLabProject, MRItem, PrCheckItem, PrCommentItem, RepoEntry};
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_base::{MarkdownOptions, editor, text_view};
use nsh_core::prelude::*;

const MR_PROVIDERS: &[(&str, &str)] = &[("github", "GitHub (gh CLI)"), ("gitlab", "GitLab")];

pub fn mr_view(st: Store) -> View {
    let st_gl_row = st.clone();
    let st_gl_row_body = st.clone();
    let st_gh_err = st.clone();
    let st_gh_err_body = st.clone();
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(10.0))
        .child(mr_header(st.clone()))
        .child(when(
            move || st_gl_row.mr.mr_provider.get() == "gitlab",
            move || mr_search_projects_row(st_gl_row_body.clone()).into_element(),
        ))
        .child(when(
            move || {
                st_gh_err.mr.mr_provider.get() == "github"
                    && !st_gh_err.mr.mr_gh_auth_error.get().is_empty()
            },
            move || gh_auth_recovery_banner(st_gh_err_body.clone()).into_element(),
        ))
        .child(mr_body(st))
}

fn mr_header(st: Store) -> View {
    let st_load = st.clone();
    let st_draft = st.clone();
    let st_state = st.clone();
    let st_cfg = st.clone();
    let st_prov = st.clone();
    let st_gl_input = st.clone();
    let st_gl_pid = st.clone();
    let st_draft_lbl = st.clone();
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(k::heading("Pull & Merge Requests", 15.0))
                        .child(k::select_pills(
                            MR_PROVIDERS,
                            st.mr.mr_provider,
                            move |v| st_prov.switch_mr_provider(&v),
                            "mr-provider-",
                        )),
                )
                .child(k::text_label_dyn(
                    move || {
                        if st_cfg.mr.mr_provider.get() == "github" {
                            let repo = st_cfg.mr.mr_gh_repo.get();
                            let repo_lbl = if repo.trim().is_empty() {
                                let cwd = st_cfg.mission.ledger.get().task.effective_cwd.clone();
                                if cwd.trim().is_empty() {
                                    "Active workspace".to_string()
                                } else {
                                    cwd
                                }
                            } else {
                                repo
                            };
                            let status = if !st_cfg.mr.mr_gh_auth_error.get().is_empty() {
                                "gh auth required"
                            } else {
                                "gh authenticated"
                            };
                            k::sh(format!("{repo_lbl} · {status}"))
                        } else {
                            let c = st_cfg.mr.gitlab_config.get();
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
                        }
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
                .child(when(
                    move || st_gl_input.mr.mr_provider.get() == "gitlab",
                    move || {
                        k::labeled_text_field_inline(
                            "项目",
                            st_gl_pid.mr.mr_project_id,
                            "ID 或 group/name",
                            "input-mr-project",
                            34.0,
                        )
                        .w(px(210.0))
                        .into_element()
                    },
                ))
                .child(k::select_pills(
                    crate::ui_copy::MR_STATE_FILTERS,
                    st.mr.mr_state_filter,
                    move |v| {
                        st_state.mr.mr_state_filter.set(v);
                        if st_state.mr.mr_provider.get() == "github"
                            || !st_state.mr.mr_project_id.get().trim().is_empty()
                        {
                            st_state.refresh_mr_view();
                        }
                    },
                    "mr-state-",
                ))
                .child(k::btn_loading(
                    "Refresh",
                    "加载中…",
                    st.mr.mr_loading,
                    k::BtnKind::Primary,
                    "btn-load-mrs",
                    move || st_load.refresh_mr_view(),
                ))
                .child(k::btn_small(
                    if st_draft_lbl.mr.mr_provider.get() == "github" {
                        "+ Create Draft PR"
                    } else {
                        "创建 Draft MR"
                    },
                    k::BtnKind::Secondary,
                    "btn-open-draft-mr",
                    move || st_draft.open_draft_mr(),
                )),
        )
}

fn gh_auth_recovery_banner(st: Store) -> View {
    let st_msg = st.clone();
    let st_retry = st.clone();
    card()
        .test_id("gh-auth-recovery-banner")
        .p(px(12.0))
        .bg(t::tone_bg("bad"))
        .border_color(t::bad())
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(px(4.0))
                .child(k::text_label("GitHub CLI Setup Required", 12.5, t::bad()))
                .child(k::text_label_dyn(
                    move || k::sh(st_msg.mr.mr_gh_auth_error.get()),
                    11.5,
                    t::text(),
                ))
                .child(k::mono_label(
                    "gh auth login".to_string(),
                    11.0,
                    t::accent_soft(),
                )),
        )
        .child(k::btn_small(
            "Retry",
            k::BtnKind::Secondary,
            "btn-gh-auth-retry",
            move || st_retry.load_github_prs(),
        ))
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
                st.mr.mr_search,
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
                st.mr.mr_loading,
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
        move || st_items.mr.mr_projects.get(),
        |p: &GitLabProject| p.id.to_string(),
        move |item: ReadSignal<GitLabProject>, _| -> AnyElement {
            let st_press = st.clone();
            let p = item.get();
            let pid = p.id.to_string();
            let label = format!("{} ({})", p.path_with_namespace, p.id);
            k::interactive_row("", move || {
                st_press.mr.mr_project_id.set(pid.clone());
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
    let st_empty_msg = st.clone();
    let st_rows = st.clone();
    let st_hdr = st.clone();
    let st_cnt = st.clone();
    view()
        .flex_1()
        .h_full()
        .flex_row()
        .gap(px(10.0))
        .child(
            card()
                .w(px(310.0))
                .min_w(px(310.0))
                .h_full()
                .flex_col()
                .child(
                    view()
                        .px(px(10.0))
                        .py(px(7.0))
                        .border_b(px(1.0))
                        .border_color(t::hairline())
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::text_label_dyn(
                            move || {
                                k::sh(if st_hdr.mr.mr_provider.get() == "github" {
                                    "PULL REQUESTS"
                                } else {
                                    "MERGE REQUESTS"
                                })
                            },
                            10.5,
                            t::text_muted(),
                        ))
                        .child(k::text_label_dyn(
                            move || k::sh(format!("{}", st_cnt.mr.mr_list.get().len())),
                            10.5,
                            t::text_muted(),
                        )),
                )
                .child(
                    scroll().flex_1().w_full().h_full().child(
                        view()
                            .flex_col()
                            .gap(px(6.0))
                            .p(px(8.0))
                            .child(when(
                                move || {
                                    !st_empty.mr.mr_loading.get()
                                        && st_empty.mr.mr_list.get().is_empty()
                                        && st_empty.mr.mr_gh_auth_error.get().is_empty()
                                },
                                move || {
                                    let is_gh = st_empty_msg.mr.mr_provider.get() == "github";
                                    k::empty_state(
                                        "",
                                        if is_gh {
                                            "No Pull Requests"
                                        } else {
                                            "暂无 MR 记录"
                                        },
                                        if is_gh {
                                            "Click Refresh to query GitHub PRs via `gh pr list`"
                                        } else {
                                            "输入项目 ID 后点击「Refresh」，或搜索 GitLab 项目"
                                        },
                                    )
                                    .into_element()
                                },
                            ))
                            .child(each(
                                move || st_list.mr.mr_list.get(),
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

fn pr_checks_summary_line(m: &MRItem) -> Option<(String, AdaptiveColor)> {
    if m.checks_total <= 0 {
        return None;
    }
    if m.checks_failed > 0 {
        Some((
            format!(
                "✗ {}/{} checks · {} failed",
                m.checks_passed, m.checks_total, m.checks_failed
            ),
            t::bad(),
        ))
    } else if m.checks_pending > 0 {
        Some((
            format!(
                "◷ {}/{} checks · {} pending",
                m.checks_passed, m.checks_total, m.checks_pending
            ),
            t::warn(),
        ))
    } else {
        Some((
            format!(
                "✓ {}/{} checks · all passed",
                m.checks_passed, m.checks_total
            ),
            t::ok(),
        ))
    }
}

fn mr_list_row(st: Store, m: &MRItem) -> nsh_base::ButtonElement {
    let st_bg = st.clone();
    let st_sel = st.clone();
    let is_gh = st.mr.mr_provider.get() == "github";
    let iid = m.iid;
    let id_badge = if is_gh {
        format!("#{iid}")
    } else {
        format!("!{iid}")
    };
    let checks_line = if is_gh {
        pr_checks_summary_line(m)
    } else {
        None
    };
    k::interactive_row(&format!("mr-row-{iid}"), move || st.select_mr(iid))
        .w_full()
        .p(px(10.0))
        .rounded(px(10.0))
        .selected(move || st_sel.mr.mr_sel.get() == iid)
        .bg(move || {
            if st_bg.mr.mr_sel.get() == iid {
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
                .child(k::pill(id_badge, "accent"))
                .when(m.draft, |v| v.child(k::pill("Draft", "warn")))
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
        .when_some(checks_line, |v, (txt, col)| {
            v.child(k::text_label(txt, 10.6, col))
        })
}

fn mr_ci_checks_card(st: Store) -> View {
    let st_cnt = st.clone();
    let st_list = st.clone();
    let st_empty = st.clone();
    let st_send = st.clone();
    let st_ref = st.clone();

    card()
        .test_id("mr-ci-checks-panel")
        .flex_1()
        .max_h(px(185.0))
        .p(px(10.0))
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(k::text_label("CI Checks", 12.2, t::text()))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(k::text_label_dyn(
                            move || {
                                let checks = st_cnt.mr.mr_checks.get();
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
                            t::text_muted(),
                        ))
                        .child(k::btn_small_loading(
                            "↻",
                            "…",
                            st.mr.mr_checks_loading,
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
                    .gap(px(4.0))
                    .child(when(
                        move || {
                            !st_empty.mr.mr_checks_loading.get()
                                && st_empty.mr.mr_checks.get().is_empty()
                        },
                        || {
                            k::text_label(
                                "No CI checks reported for this PR.",
                                11.2,
                                t::text_muted(),
                            )
                            .into_element()
                        },
                    ))
                    .child(each(
                        move || {
                            st_list
                                .mr
                                .mr_checks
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
                                "pass" => ("✓", t::ok(), "Pass", "ok"),
                                "fail" => ("✗", t::bad(), "Fail", "bad"),
                                _ => ("◷", t::warn(), "Pending", "warn"),
                            };
                            view()
                                .w_full()
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(if is_fail {
                                    t::tone_bg("bad")
                                } else {
                                    t::card_alt()
                                })
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    view()
                                        .flex_1()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(k::text_label(icon, 11.5, icon_col))
                                        .child(k::mono_label(chk.name.clone(), 11.2, t::text())),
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
        .max_h(px(185.0))
        .p(px(10.0))
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(k::text_label("Review Comments", 12.2, t::text()))
                .child(k::text_label_dyn(
                    move || {
                        let n = st_cnt.mr.mr_comments.get().len();
                        k::sh(format!("{n} comments"))
                    },
                    10.8,
                    t::text_muted(),
                )),
        )
        .child(
            scroll().flex_1().w_full().child(
                view()
                    .flex_col()
                    .gap(px(6.0))
                    .child(when(
                        move || {
                            !st_empty.mr.mr_comments_loading.get()
                                && st_empty.mr.mr_comments.get().is_empty()
                        },
                        || {
                            k::text_label("No reviewer comments yet.", 11.2, t::text_muted())
                                .into_element()
                        },
                    ))
                    .child(each(
                        move || {
                            st_list
                                .mr
                                .mr_comments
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
                                .p(px(8.0))
                                .rounded(px(7.0))
                                .bg(t::card_alt())
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    view()
                                        .flex_1()
                                        .flex_col()
                                        .gap(px(3.0))
                                        .child(
                                            view()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(k::text_label(
                                                    format!("@{}", c.author),
                                                    11.2,
                                                    t::text(),
                                                ))
                                                .when_some(loc, |v, l| {
                                                    v.child(k::mono_label(
                                                        l,
                                                        10.4,
                                                        t::accent_soft(),
                                                    ))
                                                }),
                                        )
                                        .child(
                                            text(c.body.clone())
                                                .text_size(px(11.2))
                                                .text_color(t::text_muted())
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

fn mr_detail_diff(st: Store) -> View {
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
        .max_h(px(145.0))
        .p(px(12.0))
        .flex_col()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(k::text_label_dyn(
                            move || {
                                let d = st_num.mr.mr_detail.get();
                                if d.iid > 0 {
                                    let prefix = if st_num.mr.mr_provider.get() == "github" {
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
                            t::text_muted(),
                        ))
                        .child(
                            text(move || k::sh(st_title.mr.mr_detail.get().title))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t::text())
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
                            let u = st_open_url.mr.mr_detail.get().web_url;
                            if !u.trim().is_empty() {
                                spawn(async move {
                                    let _ = open_url(u).await;
                                });
                            }
                        },
                    )
                    .disabled(move || st_open_dis.mr.mr_detail.get().web_url.trim().is_empty())
                    .opacity(move || {
                        if st_open_op.mr.mr_detail.get().web_url.trim().is_empty() {
                            0.45_f32
                        } else {
                            1.0_f32
                        }
                    }),
                ),
        )
        .child(
            scroll().max_h(px(80.0)).child(
                text_view()
                    .w_full()
                    .markdown(move || k::some_sh(st_desc.mr.mr_detail.get().description))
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
        .child(when(
            move || st_gh_strip.mr.mr_provider.get() == "github" && st_gh_strip.mr.mr_sel.get() > 0,
            move || {
                view()
                    .w_full()
                    .flex_row()
                    .gap(px(10.0))
                    .child(mr_ci_checks_card(st_gh_checks.clone()))
                    .child(mr_review_comments_card(st_gh_comments.clone()))
                    .into_element()
            },
        ))
        .child(
            view()
                .flex_1()
                .h_full()
                .child(super::diff_panel::diff_panel(
                    st.mr.mr_files,
                    st.mr.mr_patch,
                    st.mr.mr_summary,
                    st.mr.mr_diff_sel,
                    st.mr.mr_all_files,
                    st.mr.mr_diff_layout,
                    st.mr.mr_diff_loading,
                    st.mr.mr_diff_error,
                    "该 Merge Request 暂无文件差异",
                    "选择左侧 Merge Request 或点击刷新以加载远端代码变更",
                    move || {
                        let iid = st_ref.mr.mr_sel.get();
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
                            st.diff.code_path_menu_open,
                            move || st_path_toggle.toggle_code_path_menu(),
                            move || st_path_target.active_code_target_path(),
                            "code-",
                            44,
                        ))
                        .child(k::btn_small_loading(
                            "打开当前任务目录",
                            "加载中…",
                            st.code.code_loading,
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
                        st.code.code_root_input,
                        "/Users/you/Git/project",
                        "input-code-root",
                        34.0,
                    )
                    .flex_1(),
                )
                .child(k::btn_loading(
                    "打开工程",
                    "加载中…",
                    st.code.code_loading,
                    k::BtnKind::Primary,
                    "btn-code-open-root",
                    move || {
                        let p = st_open.code.code_root_input.get();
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
                let sub = st_up.code.code_subdir.get();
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
                let sub = st_crumb.code.code_subdir.get();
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
                    move || {
                        !st_empty.code.code_loading.get()
                            && st_empty.code.code_entries.get().is_empty()
                    },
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
                    move || st_list.code.code_entries.get(),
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
    let st_path = st.code.code_sel_path;
    let st_content = st.code.code_file_content;
    let st_lang = st.code.code_sel_path;
    let st_info = st.code.code_file_info;
    let st_err = st.code.code_err;
    let st_err_txt = st.code.code_err;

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
