use crate::state::{Store, node_status_zh};
use crate::theme as t;
use crate::types::{
    DecisionRecord, HypothesisRecord, NodeViewDto, PlanStep, VerificationRecord, WorkUnitRecord,
    status_label_zh, status_tone,
};
use crate::ui_kit as k;
use crate::ui_kit::card;
use nsh_base::{MarkdownOptions, text_view};
use nsh_core::prelude::*;

pub fn context_tab(st: Store) -> View {
    let st_sub = st.clone();
    view()
        .flex_1()
        .h_full()
        .flex_col()
        .gap(px(10.0))
        .child(view().flex_row().items_center().child(k::select_pills(
            &[
                ("plan", "计划与工作单元"),
                ("hypotheses", "假设与决策"),
                ("dag", "工作流 DAG"),
                ("verify", "独立验收记录"),
                ("capsule", "跨 Harness 胶囊"),
                ("rules", "规则与 MCP"),
            ],
            st.capsule.ctx_subtab,
            move |v| {
                st_sub.capsule.ctx_subtab.set(v.clone());
                if v == "dag" {
                    st_sub.refresh_workflow_graph();
                } else if v == "rules" {
                    st_sub.load_task_instructions();
                }
            },
            "ctx-sub-",
        )))
        .child(context_router(st))
}

fn context_router(st: Store) -> AnyElement {
    let s1 = st.clone();
    let s2 = st.clone();
    let s3 = st.clone();
    let s4 = st.clone();
    let s5 = st.clone();
    let s6 = st.clone();
    view()
        .flex_1()
        .h_full()
        .child(when(
            move || s1.capsule.ctx_subtab.get() == "plan",
            move || plan_view(s1.clone()).into_element(),
        ))
        .child(when(
            move || s2.capsule.ctx_subtab.get() == "hypotheses",
            move || hypotheses_view(s2.clone()).into_element(),
        ))
        .child(when(
            move || s3.capsule.ctx_subtab.get() == "dag",
            move || dag_view(s3.clone()).into_element(),
        ))
        .child(when(
            move || s4.capsule.ctx_subtab.get() == "verify",
            move || verifications_view(s4.clone()).into_element(),
        ))
        .child(when(
            move || s5.capsule.ctx_subtab.get() == "capsule",
            move || capsule_view(s5.clone()).into_element(),
        ))
        .child(when(
            move || s6.capsule.ctx_subtab.get() == "rules",
            move || rules_view(s6.clone()).into_element(),
        ))
        .into_element()
}

fn plan_approval_bar(st: Store) -> AnyElement {
    let st_cond = st.clone();
    when(
        move || {
            st_cond
                .mission
                .ledger
                .get()
                .open_gates
                .iter()
                .any(|g| g.kind == "plan_approval")
        },
        move || {
            let st_approve = st.clone();
            let st_revise = st.clone();
            let st_submit_rev = st.clone();
            let st_note = st.clone();
            let st_busy_rev = st.clone();
            let st_busy_app = st.clone();
            let st_rev_cond = st.clone();

            view()
                .flex_col()
                .gap(px(10.0))
                .px(px(14.0))
                .py(px(12.0))
                .rounded(px(10.0))
                .bg(t::warn().opacity(0.12))
                .border(px(1.0))
                .border_color(t::warn().opacity(0.45))
                .test_id("plan-approval-banner")
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            view()
                                .flex_1()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    text("只读计划已生成 · 等待确认后开始修改文件")
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(t::warn()),
                                )
                                .child(
                                    text(
                                        "当前仅完成代码库只读分析，尚未对工作区文件进行任何修改。",
                                    )
                                    .text_size(px(11.8))
                                    .text_color(t::text_sec()),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(k::btn(
                                    "修改计划",
                                    k::BtnKind::Secondary,
                                    "btn-plan-revise",
                                    move || {
                                        if let Some(g) = st_revise
                                            .mission
                                            .ledger
                                            .get()
                                            .open_gates
                                            .iter()
                                            .find(|g| g.kind == "plan_approval")
                                            .cloned()
                                        {
                                            let note = st_revise.gate_note_signal(&g.id).get();
                                            if !st_revise.gates.plan_revise_open.get() {
                                                st_revise.set_plan_revise_open(true);
                                            } else if !note.trim().is_empty()
                                                && st_busy_rev.gates.busy_gate.get() != g.id
                                            {
                                                st_revise.set_plan_revise_open(false);
                                                st_revise.resolve_gate_with_note(
                                                    &g.id,
                                                    "revise_plan",
                                                    &g.action_digest,
                                                    g.revision,
                                                    &note,
                                                );
                                            } else {
                                                st_revise.set_plan_revise_open(false);
                                            }
                                        }
                                    },
                                ))
                                .child(k::btn(
                                    "批准并开始实现",
                                    k::BtnKind::Primary,
                                    "btn-plan-approve-implement",
                                    move || {
                                        if let Some(g) = st_approve
                                            .mission
                                            .ledger
                                            .get()
                                            .open_gates
                                            .iter()
                                            .find(|g| g.kind == "plan_approval")
                                            .cloned()
                                        {
                                            if st_busy_app.gates.busy_gate.get() == g.id {
                                                return;
                                            }
                                            st_approve.resolve_gate_with_note(
                                                &g.id,
                                                "approve_implement",
                                                &g.action_digest,
                                                g.revision,
                                                "",
                                            );
                                        }
                                    },
                                )),
                        ),
                )
                .child(when(
                    move || st_rev_cond.gates.plan_revise_open.get(),
                    move || {
                        let gid = st_note
                            .mission
                            .ledger
                            .get()
                            .open_gates
                            .iter()
                            .find(|g| g.kind == "plan_approval")
                            .map(|g| g.id.clone())
                            .unwrap_or_default();
                        let note_sig = st_note.gate_note_signal(&gid);
                        let st_sub = st_submit_rev.clone();
                        view()
                            .flex_col()
                            .gap(px(8.0))
                            .pt(px(4.0))
                            .child(k::labeled_text_field(
                                "修改计划反馈（Agent 将保持只读重新规划）",
                                note_sig,
                                "输入遗漏的边界条件、目标模块或约束…",
                                "input-plan-revise-feedback",
                                true,
                                56.0,
                            ))
                            .child(view().flex_row().justify_end().gap(px(8.0)).child(k::btn(
                                "提交修改意见",
                                k::BtnKind::Primary,
                                "btn-plan-revise-submit",
                                move || {
                                    if let Some(g) = st_sub
                                        .mission
                                        .ledger
                                        .get()
                                        .open_gates
                                        .iter()
                                        .find(|g| g.kind == "plan_approval")
                                        .cloned()
                                    {
                                        if st_sub.gates.busy_gate.get() == g.id {
                                            return;
                                        }
                                        let note = st_sub.gate_note_signal(&g.id).get();
                                        st_sub.set_plan_revise_open(false);
                                        st_sub.resolve_gate_with_note(
                                            &g.id,
                                            "revise_plan",
                                            &g.action_digest,
                                            g.revision,
                                            &note,
                                        );
                                    }
                                },
                            )))
                            .into_element()
                    },
                ))
                .into_element()
        },
    )
    .into_element()
}

fn rules_view(st: Store) -> View {
    let st_ref = st.clone();
    let st_loading = st.clone();
    let st_err_c = st.clone();
    let st_err_b = st.clone();
    let st_files_empty = st.clone();
    let st_files = st.clone();
    let st_mcp_empty = st.clone();
    let st_mcp = st.clone();

    card().flex_1().h_full().test_id("ctx-rules-view").child(
        scroll().w_full().h_full().child(
            view()
                .flex_col()
                .gap(px(12.0))
                .p(px(16.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::heading("项目指令文件 (AGENTS.md / CLAUDE.md)", 13.5))
                        .child(k::btn_small(
                            "刷新",
                            k::BtnKind::Ghost,
                            "btn-refresh-rules",
                            move || st_ref.load_task_instructions(),
                        )),
                )
                .child(when(
                    move || st_loading.capsule.task_instructions_loading.get(),
                    || k::text_label("正在扫描工作区指令文件与活跃 MCP…", 11.5, t::accent_soft()).into_element(),
                ))
                .child(when(
                    move || !st_err_c.capsule.task_instructions_error.get().is_empty(),
                    move || {
                        let s = st_err_b.clone();
                        text(move || k::sh(s.capsule.task_instructions_error.get()))
                            .text_size(px(11.5))
                            .text_color(t::bad())
                            .into_element()
                    },
                ))
                .child(when(
                    move || st_files_empty.capsule.task_instructions.get().files.is_empty(),
                    || {
                        k::empty_state(
                            "",
                            "未发现工作区指令文件",
                            "在仓库根目录添加 AGENTS.md、CLAUDE.md、.claude/commands/*.md 或 .omp/mcp.json 后将显示在此处",
                        )
                        .into_element()
                    },
                ))
                .child(each(
                    move || st_files.capsule.task_instructions.get().files.clone(),
                    |f: &crate::types::InstructionFileItem| f.relative_path.clone(),
                    move |item: ReadSignal<crate::types::InstructionFileItem>, _| -> AnyElement {
                        let f = item.get();
                        let size_label = if f.truncated {
                            format!("{} bytes · 已截断预览", f.size_bytes)
                        } else {
                            format!("{} bytes", f.size_bytes)
                        };
                        k::well()
                            .w_full()
                            .p(px(10.0))
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        text(f.relative_path.clone())
                                            .text_size(px(12.2))
                                            .font_family("SF Mono, Menlo, monospace")
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t::text()),
                                    )
                                    .child(k::text_label(
                                        format!("{} · {}", f.kind, size_label),
                                        10.8,
                                        t::text_muted(),
                                    )),
                            )
                            .child(
                                text(f.preview)
                                    .text_size(px(11.2))
                                    .font_family("SF Mono, Menlo, monospace")
                                    .text_color(t::text_sec())
                                    .select_text(),
                            )
                            .into_element()
                    },
                ))
                .child(k::heading("当前任务生效的 MCP Servers", 13.5))
                .child(when(
                    move || st_mcp_empty.capsule.task_instructions.get().mcp_servers.is_empty(),
                    || {
                        k::empty_state(
                            "",
                            "当前任务无活跃 MCP 服务器",
                            "可在「设置 → MCP Servers 工具注册表」中配置全局或工作区级 MCP 服务",
                        )
                        .into_element()
                    },
                ))
                .child(each(
                    move || st_mcp.capsule.task_instructions.get().mcp_servers.clone(),
                    |s: &crate::types::McpServerSummaryItem| format!("{}:{}", s.source, s.name),
                    move |item: ReadSignal<crate::types::McpServerSummaryItem>, _| -> AnyElement {
                        let s = item.get();
                        let badge = format!("{} · {}", s.transport.to_uppercase(), s.source);
                        let meta = if s.secret_count > 0 {
                            format!("{} 项密钥已脱敏", s.secret_count)
                        } else {
                            "无密钥".to_string()
                        };
                        k::well()
                            .w_full()
                            .p(px(10.0))
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        text(s.name)
                                            .text_size(px(12.2))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t::text()),
                                    )
                                    .child(k::text_label(badge, 10.8, t::accent())),
                            )
                            .child(
                                text(s.target)
                                    .text_size(px(11.2))
                                    .font_family("SF Mono, Menlo, monospace")
                                    .text_color(t::text_sec()),
                            )
                            .child(k::text_label(meta, 10.5, t::text_muted()))
                            .into_element()
                    },
                )),
        ),
    )
}

fn plan_view(st: Store) -> View {
    let st_plan_items = st.clone();
    let st_plan_empty = st.clone();
    let st_plan_badge = st.clone();
    let st_wu_items = st.clone();
    let st_wu_empty = st.clone();
    card().flex_1().h_full().child(
        scroll().w_full().h_full().child(
            view()
                .flex_col()
                .gap(px(12.0))
                .p(px(16.0))
                .child(plan_approval_bar(st.clone()))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::heading("执行计划 Plan", 13.5))
                        .child(
                            text(move || {
                                let l = st_plan_badge.mission.ledger.get();
                                let n = l.plan.len();
                                let ro = l.task.plan_mode
                                    && matches!(
                                        l.task.plan_phase.as_deref(),
                                        Some("planning" | "awaiting_plan_approval")
                                    );
                                if ro {
                                    k::sh(format!("{n} STEPS · READ-ONLY"))
                                } else {
                                    k::sh(String::new())
                                }
                            })
                            .text_size(px(10.8))
                            .font_family("SF Mono, Menlo, monospace")
                            .text_color(t::text_muted()),
                        ),
                )
                .child(when(
                    move || st_plan_empty.mission.ledger.get().plan.is_empty(),
                    || {
                        k::empty_state("", "暂无执行计划", "Agent 拆解任务步骤后将自动同步到这里")
                            .into_element()
                    },
                ))
                .child(each(
                    move || st_plan_items.mission.ledger.get().plan.clone(),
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
                            .child(k::status_pill_dynamic(move || status_sig.get().status))
                            .into_element()
                    },
                ))
                .child(k::heading("工作单元 Work Units", 13.5))
                .child(when(
                    move || st_wu_empty.mission.ledger.get().work_units.is_empty(),
                    || {
                        k::empty_state(
                            "",
                            "暂无工作单元",
                            "任务开始并行或分阶段执行后会展示各工作单元状态",
                        )
                        .into_element()
                    },
                ))
                .child(each(
                    move || st_wu_items.mission.ledger.get().work_units.clone(),
                    |w: &WorkUnitRecord| w.id.clone(),
                    move |item: ReadSignal<WorkUnitRecord>, _| -> AnyElement {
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
                            .child(k::status_pill_dynamic(move || item.get().status))
                            .into_element()
                    },
                )),
        ),
    )
}

fn hypotheses_view(st: Store) -> View {
    let s_h = st.clone();
    let s_h_empty = st.clone();
    let s_d = st.clone();
    let s_d_empty = st.clone();
    card().flex_1().h_full().child(
        scroll().w_full().h_full().child(
            view()
                .flex_col()
                .gap(px(12.0))
                .p(px(16.0))
                .child(k::heading("假设 Hypotheses（Super-agent 自我建模）", 13.5))
                .child(when(
                    move || s_h_empty.mission.ledger.get().hypotheses.is_empty(),
                    || {
                        k::empty_state(
                            "",
                            "暂无假设记录",
                            "Agent 排查问题时会记录验证中的假设与证据",
                        )
                        .into_element()
                    },
                ))
                .child(each(
                    move || s_h.mission.ledger.get().hypotheses.clone(),
                    |h: &HypothesisRecord| h.id.clone(),
                    |item: ReadSignal<HypothesisRecord>, _| -> AnyElement {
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
                                    .child(k::pill(
                                        status_label_zh(&st_label),
                                        status_tone(&st_label2),
                                    )),
                            )
                            .when(has_ev, move |v| {
                                v.child(k::text_label(evidence.clone(), 11.5, t::text_muted()))
                            })
                            .into_element()
                    },
                ))
                .child(k::heading("关键决策 Decisions", 13.5))
                .child(when(
                    move || s_d_empty.mission.ledger.get().decisions.is_empty(),
                    || {
                        k::empty_state("", "暂无关键决策", "Agent 形成架构或实现取舍后会在此沉淀")
                            .into_element()
                    },
                ))
                .child(each(
                    move || s_d.mission.ledger.get().decisions.clone(),
                    |d: &DecisionRecord| d.id.clone(),
                    |item: ReadSignal<DecisionRecord>, _| -> AnyElement {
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
    let st_ver = st.clone();
    let st_add_cond = st.clone();
    let st_add_press = st.clone();
    let st_ref_press = st.clone();
    let st_hint_cond = st.clone();
    let st_err_cond = st.clone();
    let st_err_txt = st.clone();
    let st_mp_cond = st.clone();
    let st_mp_sel = st.clone();
    let st_mp_cb = st.clone();
    let st_empty_cond = st.clone();
    let st_empty_body = st.clone();
    let st_items = st.clone();
    let st_cards = st.clone();

    card().flex_1().h_full().child(
        scroll().w_full().h_full().child(
            view()
                .flex_col()
                .gap(px(12.0))
                .p(px(16.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(k::heading("工作流 DAG · 动态编排", 13.5))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    text(move || {
                                        let v = st_ver.wf.wf_graph_version.get();
                                        if v > 0 { k::sh(format!("图 v{}", v)) } else { k::sh("只读视图") }
                                    })
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t::accent_soft()),
                                )
                                .child(when(
                                    {
                                        let sc = st.clone();
                                        move || sc.wf.wf_graph_supported.get() || sc.mission.ledger.get().mode == "workflow"
                                    },
                                    {
                                        let cb = st.clone();
                                        move || view().flex_row().items_center().gap(px(6.0))
                                            .child(k::btn_small("打开编排画布", k::BtnKind::Primary, "btn-dag-open-studio", {
                                                let a = cb.clone(); move || a.studio_open_instance_current()
                                            }))
                                            .child(k::btn_small("存为模板", k::BtnKind::Secondary, "btn-dag-save-as-tpl", {
                                                let a = cb.clone(); move || a.studio_save_instance_as_template()
                                            }))
                                            .into_element()
                                    },
                                ))
                                .child(when(
                                    move || st_add_cond.wf.wf_graph_supported.get(),
                                    move || {
                                        let st_ap = st_add_press.clone();
                                        k::btn_small("+ 添加节点", k::BtnKind::Secondary, "btn-wf-add-node", move || {
                                            st_ap.open_wf_add_node("tail");
                                        })
                                        .into_element()
                                    },
                                ))
                                .child(k::btn_small("刷新", k::BtnKind::Secondary, "btn-wf-refresh", move || {
                                    st_ref_press.refresh_workflow_graph();
                                })),
                        ),
                )
                .child(when(
                    move || st_hint_cond.wf.wf_graph_supported.get(),
                    || {
                        k::text_label(
                            "支持可视化画布拖拽编排、连线与自动防环、节点级自动重试与失败策略、模板保存与版本回滚；点击「打开编排画布」进入完整编辑面板。",
                            11.5,
                            t::text_muted(),
                        )
                        .into_element()
                    },
                ))
                .child(when(
                    move || !st_err_cond.wf.wf_graph_error.get().is_empty(),
                    move || {
                        view()
                            .w_full()
                            .p(px(10.0))
                            .rounded(px(9.0))
                            .bg(t::warn().opacity(0.12))
                            .border(px(1.0))
                            .border_color(t::warn().opacity(0.4))
                            .child(k::text_label(st_err_txt.wf.wf_graph_error.get(), 11.5, t::text_sec()))
                            .into_element()
                    },
                ))
                .child(when(
                    move || st_mp_cond.wf.wf_graph_supported.get(),
                    move || {
                        let st_mpcb = st_mp_cb.clone();
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(k::text_label("并发上限", 11.5, t::text_sec()))
                            .child(k::select_pills(
                                &[
                                    ("1", "1 路"),
                                    ("2", "2 路"),
                                    ("3", "3 路"),
                                    ("4", "4 路"),
                                    ("6", "6 路"),
                                    ("8", "8 路"),
                                ],
                                st_mp_sel.wf.wf_max_parallel,
                                move |v| st_mpcb.set_wf_max_parallel(&v),
                                "wf-mp-",
                            ))
                            .into_element()
                    },
                ))
                .child(when(
                    move || {
                        let l = st_empty_cond.mission.ledger.get();
                        l.mode != "workflow" && l.workflow_nodes.is_empty()
                    },
                    move || {
                        let st_b = st_empty_body.clone();
                        view()
                            .flex_col()
                            .gap(px(10.0))
                            .p(px(24.0))
                            .rounded(px(12.0))
                            .bg(t::card_alt())
                            .border(px(1.0))
                            .border_color(t::border())
                            .items_center()
                            .child(k::text_label("当前任务尚未采用工作流 DAG 编排", 13.0, t::text()))
                            .child(k::text_label("新建任务时选择「工作流」模式（或使用自定义 workflowSpec），即可在此动态增删节点、重跑失败分支并共享集成工作区成果。", 11.5, t::text_muted()))
                            .child(
                                k::btn_small("以工作流模式新建任务", k::BtnKind::Primary, "btn-wf-new-workflow", move || {
                                    st_b.studio_open_workflow_composer();
                                })
                                .self_start(),
                            )
                            .into_element()
                    },
                ))
                .child(each(
                    move || st_items.wf_active_nodes(),
                    |n: &NodeViewDto| format!("{}|{}|{}|{}", n.node_id, n.status, n.attempt, n.depends_on.join(",")),
                    move |item: ReadSignal<NodeViewDto>, _| -> AnyElement {
                        dag_node_card(st_cards.clone(), item.get()).into_element()
                    },
                )),
        ),
    )
}

fn dag_node_card(st: Store, n: NodeViewDto) -> View {
    let kind_lbl = if n.kind_label.is_empty() {
        n.kind.clone()
    } else {
        n.kind_label.clone()
    };
    let title = if n.title.is_empty() {
        n.node_id.clone()
    } else {
        n.title.clone()
    };
    let summary = n.summary.clone();
    let has_summary = !summary.is_empty();
    let child_tid = n.child_task_id.clone().unwrap_or_default();
    let has_child = !child_tid.is_empty();
    let status = n.status.clone();
    let node_id = n.node_id.clone();
    let deps = n.depends_on.clone();
    let cmd = n.command.clone().unwrap_or_default();
    let goal = n.goal.clone().unwrap_or_default();
    let has_cmd = !cmd.trim().is_empty();
    let has_goal = !has_cmd && !goal.trim().is_empty();
    let actions = workstation_desktop_core::derive_dag_node_actions(
        &status,
        st.wf.wf_graph_supported.get(),
        has_child,
    );

    let mut dep_block = view().flex_col().gap(px(4.0));
    if deps.is_empty() {
        dep_block = dep_block.child(k::text_label(
            "并行起点（无前置依赖）",
            10.8,
            t::text_muted(),
        ));
    } else {
        let mut idx = 0;
        while idx < deps.len().min(24) {
            let row_kids: Vec<AnyElement> = deps
                .iter()
                .skip(idx)
                .take(8)
                .map(|d| k::pill(d.clone(), "accent").into_element())
                .collect();
            idx += 8;
            dep_block = dep_block.child(
                view()
                    .flex_row()
                    .gap(px(4.0))
                    .items_center()
                    .children(row_kids),
            );
        }
    }

    let mut btns: Vec<AnyElement> = Vec::new();
    if has_child {
        let st_j = st.clone();
        let tid = child_tid.clone();
        let lbl = if status == "running" {
            "打开子任务 →".to_string()
        } else {
            format!("打开子任务 {} →", crate::timeline::truncate_chars(&tid, 14))
        };
        btns.push(
            k::btn_small(
                lbl,
                k::BtnKind::Secondary,
                &format!("wf-open-child-{}", node_id),
                move || st_j.select_task(&tid),
            )
            .into_element(),
        );
        if actions.can_steer_child {
            let st_s = st.clone();
            let tid_s = child_tid.clone();
            btns.push(
                k::btn_small(
                    "插话纠偏",
                    k::BtnKind::Secondary,
                    &format!("wf-steer-{}", node_id),
                    move || {
                        st_s.select_task(&tid_s);
                        st_s.set_notice(
                            "已进入节点子任务会话，可直接在底部输入框输入插话并发送",
                            "info",
                        );
                    },
                )
                .into_element(),
            );
        }
    }
    if actions.can_edit {
        let st_e = st.clone();
        let nid = node_id.clone();
        btns.push(
            k::btn_small(
                "编辑",
                k::BtnKind::Secondary,
                &format!("wf-edit-{}", node_id),
                move || st_e.open_wf_edit_node(&nid),
            )
            .into_element(),
        );
    }
    if actions.can_retry {
        let st_r = st.clone();
        let nid = node_id.clone();
        btns.push(
            k::btn_small(
                "重跑",
                k::BtnKind::Primary,
                &format!("wf-retry-{}", node_id),
                move || st_r.retry_wf_node(&nid, false),
            )
            .into_element(),
        );
    }
    if actions.can_remove {
        let st_rm = st.clone();
        let nid = node_id.clone();
        btns.push(
            k::btn_small(
                "移除",
                k::BtnKind::Ghost,
                &format!("wf-remove-{}", node_id),
                move || st_rm.request_wf_remove(&nid),
            )
            .into_element(),
        );
    }

    let mut card_v = view()
        .p(px(13.0))
        .rounded(px(11.0))
        .border(px(1.0))
        .border_color(t::border())
        .bg(t::card_alt())
        .flex_col()
        .gap(px(7.0))
        .test_id(&format!("wf-card-{}", node_id))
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
                        .child(k::text_label(title, 12.5, t::text()))
                        .child(k::text_label(
                            format!("尝试 {}", n.attempt),
                            10.5,
                            t::text_muted(),
                        )),
                )
                .child(k::pill(node_status_zh(&status), status_tone(&status))),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(k::text_label("依赖", 10.8, t::text_muted()))
                .child(dep_block),
        );

    if has_cmd {
        card_v = card_v.child(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(7.0))
                .bg(t::well())
                .child(k::mono_label(format!("$ {}", cmd), 11.0, t::code_fg())),
        );
    } else if has_goal {
        card_v = card_v.child(k::text_label(
            crate::timeline::truncate_chars(goal.trim(), 120),
            11.2,
            t::text_muted(),
        ));
    }
    if has_summary {
        card_v = card_v.child(k::text_label(summary, 11.5, t::text_sec()));
    }
    if !btns.is_empty() {
        card_v = card_v.child(view().flex_row().items_center().gap(px(6.0)).children(btns));
    }
    card_v
}

fn verifications_view(st: Store) -> View {
    let st_v = st.clone();
    let st_ng = st.clone();
    let st_card = st.clone();
    card().flex_1().h_full().child(
        scroll().w_full().h_full().child(
            view()
                .flex_col()
                .gap(px(10.0))
                .p(px(16.0))
                .child(k::heading("独立验收记录（不信自报，只看证据）", 13.5))
                .child(when(
                    move || {
                        let l = st_ng.mission.ledger.get();
                        !l.task.id.is_empty() && !l.is_git_repo
                    },
                    || {
                        view()
                            .w_full()
                            .px(px(12.0))
                            .py(px(8.0))
                            .rounded(px(9.0))
                            .bg(t::warn().opacity(0.10))
                            .border(px(1.0))
                            .border_color(t::warn().opacity(0.32))
                            .test_id("verify-non-git-notice")
                            .child(k::text_label(
                                "当前工作区不是 Git 仓库，已禁用快照回退按钮",
                                11.5,
                                t::warn(),
                            ))
                            .into_element()
                    },
                ))
                .child(each(
                    move || st_v.mission.ledger.get().verifications.clone(),
                    |v: &VerificationRecord| v.id.clone(),
                    move |item: ReadSignal<VerificationRecord>, _| -> AnyElement {
                        let v = item.get();
                        let log_summary = v
                            .log_digest
                            .get("summary")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("");
                        let vm = workstation_desktop_core::derive_verification_card_vm(
                            v.attempt,
                            &v.status,
                            &v.status,
                            log_summary,
                            &v.commands,
                        );
                        let passed = vm.passed;
                        let summary = vm.summary;
                        let cmds = vm.commands_joined;
                        let has_cmds = !cmds.is_empty();
                        let title = vm.title;
                        let time = crate::timeline::format_time_hms(v.created_at);
                        let is_git = st_card.mission.ledger.get().is_git_repo;
                        let matched_cp = st_card.checkpoint_for_verification(&v);
                        let st_rw = st_card.clone();
                        let vid = v.id.clone();
                        view()
                            .p(px(12.0))
                            .rounded(px(11.0))
                            .bg(if passed {
                                t::ok().opacity(0.07)
                            } else {
                                t::bad().opacity(0.07)
                            })
                            .border(px(1.0))
                            .border_color(if passed {
                                t::ok().opacity(0.3)
                            } else {
                                t::bad().opacity(0.3)
                            })
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(k::text_label(
                                        title,
                                        12.5,
                                        if passed { t::ok() } else { t::bad() },
                                    ))
                                    .child(
                                        view()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(k::mono_label(time, 10.5, t::text_muted()))
                                            .when(is_git && matched_cp.is_some(), move |row| {
                                                let cp_fk = matched_cp.clone().unwrap();
                                                let cp_rw = cp_fk.clone();
                                                let st_fk = st_rw.clone();
                                                let st_btn = st_rw.clone();
                                                row.child(k::btn_small(
                                                    "从快照分叉",
                                                    k::BtnKind::Secondary,
                                                    &format!("btn-verify-fork-{vid}"),
                                                    move || st_fk.request_fork(cp_fk.clone()),
                                                ))
                                                .child(k::btn_small(
                                                    "回退到此轮前",
                                                    k::BtnKind::Secondary,
                                                    &format!("btn-verify-rewind-{vid}"),
                                                    move || st_btn.request_rewind(cp_rw.clone()),
                                                ))
                                            }),
                                    ),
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

    card().flex_1().h_full().child(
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
                            .child(k::text_label(
                                "切换不同 Agent 内核前预览要交接的压缩上下文",
                                11.5,
                                t::text_muted(),
                            )),
                    )
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child({
                                let st_cap_opts = st_cap.clone();
                                let st_cap_p = st_cap.clone();
                                super::shell::driver_picker(
                                    st_cap_p,
                                    move || st_cap_opts.driver_options(true),
                                    st.capsule.capsule_driver,
                                    move |v| st_cap.capsule.capsule_driver.set(v),
                                    "capsule-driver-",
                                )
                            })
                            .child(k::btn_loading(
                                "生成胶囊预览",
                                "生成中…",
                                st.capsule.capsule_loading,
                                k::BtnKind::Primary,
                                "btn-preview-capsule",
                                move || st_run.preview_capsule(),
                            )),
                    ),
            )
            .child(
                text(move || {
                    let m = st_meta.capsule.capsule_meta.get();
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
                    .bg(t::well())
                    .rounded(px(10.0))
                    .p(px(12.0))
                    .overflow_hidden()
                    .child(
                        scroll().w_full().h_full().child(
                            text_view()
                                .w_full()
                                .markdown(move || k::some_sh(st_md.capsule.capsule_md.get()))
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
