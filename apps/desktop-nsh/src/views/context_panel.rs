use crate::state::Store;
use crate::theme as t;
use crate::ui_kit::card;
use crate::types::{Hypothesis, PlanStep, WorkUnit, WorkflowNode, status_label_zh, status_tone};
use crate::ui_kit as k;
use nsh_base::{MarkdownOptions, text_view};
use nsh_core::prelude::*;

pub fn context_tab(st: Store) -> View {
    let st_sub = st.clone();
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .child(k::select_pills(
                    &[
                        ("plan", "计划与工作单元"),
                        ("hypotheses", "假设与决策"),
                        ("dag", "工作流 DAG"),
                        ("verify", "独立验收记录"),
                        ("capsule", "跨 Harness 胶囊"),
                    ],
                    st.ctx_subtab,
                    move |v| st_sub.ctx_subtab.set(v),
                    "ctx-sub-",
                )),
        )
        .child(context_router(st))
}

fn context_router(st: Store) -> AnyElement {
    let s1 = st.clone();
    let s2 = st.clone();
    let s3 = st.clone();
    let s4 = st.clone();
    let s5 = st.clone();
    view()
        .flex_1()
        .h_full()
        .child(when(
            move || s1.ctx_subtab.get() == "plan",
            move || plan_view(s1.clone()).into_element(),
        ))
        .child(when(
            move || s2.ctx_subtab.get() == "hypotheses",
            move || hypotheses_view(s2.clone()).into_element(),
        ))
        .child(when(
            move || s3.ctx_subtab.get() == "dag",
            move || dag_view(s3.clone()).into_element(),
        ))
        .child(when(
            move || s4.ctx_subtab.get() == "verify",
            move || verifications_view(s4.clone()).into_element(),
        ))
        .child(when(
            move || s5.ctx_subtab.get() == "capsule",
            move || capsule_view(s5.clone()).into_element(),
        ))
        .into_element()
}

fn plan_view(st: Store) -> View {
    let st_plan_items = st.clone();
    let st_wu_items = st.clone();
    card()
        .flex_1()
        .h_full()
        .child(
            scroll()
                .w_full()
                .h_full()
                .child(
                    view()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(16.0))
                        .child(k::heading("执行计划 Plan", 13.5))
                        .child(each(
                            move || st_plan_items.ledger.get().plan,
                            |s: &PlanStep| s.id.clone(),
                            move |item: ReadSignal<PlanStep>, idx: ReadSignal<usize>| -> AnyElement {
                                let title_sig = item;
                                let status_sig = item;
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(10.0))
                                    .py(px(6.0))
                                    .child(
                                        text(move || k::sh(format!("{:02}", idx.get() + 1)))
                                            .text_size(px(11.5))
                                            .font_family("Menlo, monospace")
                                            .text_color(t::accent_soft())
                                            .w(px(22.0)),
                                    )
                                    .child(
                                        text(move || k::sh(title_sig.get().title))
                                            .text_size(px(12.5))
                                            .text_color(t::text())
                                            .flex_1(),
                                    )
                                    .child(status_pill_sig(move || status_sig.get().status))
                                    .into_element()
                            },
                        ))
                        .child(k::heading("工作单元 Work Units", 13.5))
                        .child(each(
                            move || st_wu_items.ledger.get().work_units,
                            |w: &WorkUnit| w.id.clone(),
                            move |item: ReadSignal<WorkUnit>, _| -> AnyElement {
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .px(px(12.0))
                                    .py(px(8.0))
                                    .rounded(px(9.0))
                                    .bg(t::card_alt())
                                    .child(
                                        text(move || k::sh(item.get().title))
                                            .text_size(px(12.0))
                                            .text_color(t::text())
                                            .flex_1(),
                                    )
                                    .child(status_pill_sig(move || item.get().status))
                                    .into_element()
                            },
                        )),
                ),
        )
}

fn status_pill_sig(status_fn: impl Fn() -> String + 'static) -> View {
    let status_fn = std::rc::Rc::new(status_fn);
    let s1 = status_fn.clone();
    let s2 = status_fn.clone();
    let s3 = status_fn.clone();
    view()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .bg(move || t::tone_bg(status_tone(&s3())))
        .child(
            text(move || k::sh(status_label_zh(&s1())))
                .text_size(px(10.5))
                .text_color(move || t::tone_color(status_tone(&s2()))),
        )
}

fn hypotheses_view(st: Store) -> View {
    let s_h = st.clone();
    let s_d = st.clone();
    card()
        .flex_1()
        .h_full()
        .child(
            scroll()
                .w_full()
                .h_full()
                .child(
                    view()
                        .flex_col()
                        .gap(px(12.0))
                        .p(px(16.0))
                        .child(k::heading("假设 Hypotheses（Super-agent 自我建模）", 13.5))
                        .child(each(
                            move || s_h.ledger.get().hypotheses,
                            |h: &Hypothesis| h.id.clone(),
                            |item: ReadSignal<Hypothesis>, _| -> AnyElement {
                                let it = item.get();
                                let statement = it.statement.clone();
                                let evidence = it.evidence.clone();
                                let has_ev = !evidence.is_empty();
                                let st_label = it.status.clone();
                                let st_label2 = it.status.clone();
                                view()
                                    .p(px(12.0))
                                    .rounded(px(10.0))
                                    .bg(t::card_alt())
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(
                                        view()
                                            .flex_row()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .child(k::text_label(statement, 12.5, t::text()).flex_1())
                                            .child(k::pill(status_label_zh(&st_label), status_tone(&st_label2))),
                                    )
                                    .when(has_ev, move |v| {
                                        v.child(k::text_label(evidence.clone(), 11.5, t::text_muted()))
                                    })
                                    .into_element()
                            },
                        ))
                        .child(k::heading("关键决策 Decisions", 13.5))
                        .child(each(
                            move || s_d.ledger.get().decisions,
                            |d: &crate::types::Decision| d.id.clone(),
                            |item: ReadSignal<crate::types::Decision>, _| -> AnyElement {
                                let it = item.get();
                                view()
                                    .p(px(12.0))
                                    .rounded(px(10.0))
                                    .bg(t::card_alt())
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(k::text_label(it.title, 12.5, t::text()))
                                    .child(k::text_label(it.rationale, 11.5, t::text_muted()))
                                    .into_element()
                            },
                        )),
                ),
        )
}

fn dag_view(st: Store) -> View {
    let st_dag = st.clone();
    card()
        .flex_1()
        .h_full()
        .child(
            scroll()
                .w_full()
                .h_full()
                .child(
                    view()
                        .flex_col()
                        .gap(px(10.0))
                        .p(px(16.0))
                        .child(k::heading("工作流 DAG 节点（workflow 模式或多阶段编排）", 13.5))
                        .child(k::text_label(
                            "节点状态由 Server 调度器实时推进；有子任务时可一键跳转",
                            11.5,
                            t::text_muted(),
                        ))
                        .child(each(
                            move || st_dag.ledger.get().workflow_nodes,
                            |n: &WorkflowNode| n.node_id.clone(),
                            move |item: ReadSignal<WorkflowNode>, _| -> AnyElement {
                                let st_for_jump = st.clone();
                                let n = item.get();
                                let kind_lbl = if n.kind_label.is_empty() { n.kind.clone() } else { n.kind_label.clone() };
                                let title = n.title.clone();
                                let summary = n.summary.clone();
                                let has_summary = !summary.is_empty();
                                let child_tid = n.child_task_id.clone().unwrap_or_default();
                                let has_child = !child_tid.is_empty();
                                let child_lbl = format!(
                                    "打开子任务 {} →",
                                    crate::timeline::truncate_chars(&child_tid, 16)
                                );
                                view()
                                    .p(px(13.0))
                                    .rounded(px(11.0))
                                    .border(px(1.0))
                                    .border_color(t::border())
                                    .bg(t::card_alt())
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                view()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .child(k::pill(kind_lbl, "accent"))
                                                    .child(k::text_label(title, 12.5, t::text())),
                                            )
                                            .child(status_pill_static(n.status.clone())),
                                    )
                                    .when(has_summary, move |v| {
                                        v.child(k::text_label(summary.clone(), 11.5, t::text_sec()))
                                    })
                                    .when(has_child, move |v| {
                                        let st_j = st_for_jump.clone();
                                        let tid = child_tid.clone();
                                        v.child(
                                            k::btn_small(child_lbl.clone(), k::BtnKind::Secondary, "", move || {
                                                st_j.select_task(&tid)
                                            })
                                            .self_start(),
                                        )
                                    })
                                    .into_element()
                            },
                        )),
                ),
        )
}

fn status_pill_static(status: String) -> View {
    k::pill(status_label_zh(&status), status_tone(&status))
}

fn verifications_view(st: Store) -> View {
    let st_v = st.clone();
    card()
        .flex_1()
        .h_full()
        .child(
            scroll()
                .w_full()
                .h_full()
                .child(
                    view()
                        .flex_col()
                        .gap(px(10.0))
                        .p(px(16.0))
                        .child(k::heading("独立验收记录（不信自报，只看证据）", 13.5))
                        .child(each(
                            move || st_v.ledger.get().verifications,
                            |v: &crate::types::Verification| v.id.clone(),
                            |item: ReadSignal<crate::types::Verification>, _| -> AnyElement {
                                let v = item.get();
                                let passed = v.status == "passed" || v.verification.status == "passed";
                                let summary = if v.verification.summary.is_empty() {
                                    v.status.clone()
                                } else {
                                    v.verification.summary.clone()
                                };
                                let cmds = v.commands.join(" && ");
                                let has_cmds = !cmds.is_empty();
                                let title = format!("第 {} 次验收 · {}", v.attempt, if passed { "通过" } else { "未通过" });
                                let time = crate::timeline::format_time_hms(v.created_at);
                                view()
                                    .p(px(12.0))
                                    .rounded(px(11.0))
                                    .bg(if passed { t::ok().opacity(0.07) } else { t::bad().opacity(0.07) })
                                    .border(px(1.0))
                                    .border_color(if passed { t::ok().opacity(0.3) } else { t::bad().opacity(0.3) })
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(
                                        view()
                                            .flex_row()
                                            .justify_between()
                                            .child(k::text_label(title, 12.5, if passed { t::ok() } else { t::bad() }))
                                            .child(k::mono_label(time, 10.5, t::text_muted())),
                                    )
                                    .child(k::text_label(summary, 12.0, t::text_sec()))
                                    .when(has_cmds, move |el| {
                                        el.child(k::mono_label(cmds.clone(), 11.0, t::accent_soft()))
                                    })
                                    .into_element()
                            },
                        )),
                ),
        )
}

fn capsule_view(st: Store) -> View {
    let st_cap = st.clone();
    let st_run = st.clone();
    let st_md = st.clone();
    let st_meta = st.clone();

    card()
        .flex_1()
        .h_full()
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(px(10.0))
                .p(px(14.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            view()
                                .flex_col()
                                .gap(px(3.0))
                                .child(k::heading("跨 Harness 上下文胶囊", 13.5))
                                .child(k::text_label("切换不同 Agent 内核前预览要交接的压缩上下文", 11.5, t::text_muted())),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(k::select_pills(
                                    &[("omp-rpc", "omp"), ("acp", "ACP Agent")],
                                    st.capsule_driver,
                                    move |v| st_cap.capsule_driver.set(v),
                                    "capsule-driver-",
                                ))
                                .child(k::btn(
                                    "生成胶囊预览",
                                    k::BtnKind::Primary,
                                    "btn-preview-capsule",
                                    move || st_run.preview_capsule(),
                                )),
                        ),
                )
                .child(
                    text(move || {
                        let m = st_meta.capsule_meta.get();
                        if m.is_empty() {
                            k::sh("选择目标 Harness 后点击「生成胶囊预览」")
                        } else {
                            k::sh(m)
                        }
                    })
                    .text_size(px(11.5))
                    .text_color(t::accent_soft()),
                )
                .child(
                    view()
                        .flex_1()
                        .bg(t::ac(0x0B111C))
                        .rounded(px(10.0))
                        .p(px(12.0))
                        .overflow_hidden()
                        .child(
                            scroll()
                                .w_full()
                                .h_full()
                                .child(
                                    text_view()
                                        .w_full()
                                        .markdown(move || k::some_sh(st_md.capsule_md.get()))
                                        .options(MarkdownOptions {
                                            streaming: false,
                                            math: false,
                                            ..Default::default()
                                        }),
                                ),
                        ),
                ),
        )
}
