//! L3 门禁裁决卡：纯 Props + on_choose 回调，零 Store / RPC。

use crate::theme as t;
use crate::ui_kit as k;
use crate::ui_kit::{Metric, Paint, Space, card};
use nsh_core::prelude::*;

/// 即时可选裁决项。
#[derive(Debug, Clone)]
pub struct GateChoiceVm {
    pub id: String,
    pub label: String,
    pub kind: k::BtnKind,
}

/// 「更多授权」披露项。
#[derive(Debug, Clone)]
pub struct GateDisclosureChoiceVm {
    pub id: String,
    pub label: String,
    pub kind: k::BtnKind,
    pub scope_hint: String,
    pub rule_prefixes: Vec<String>,
}

/// 门禁裁决卡纯展示入参（可嵌入 UI Gallery）。
pub struct GateApprovalCardProps<'a> {
    pub title: &'a str,
    pub risk_label: &'a str,
    pub risk_tone: &'a str,
    pub summary: &'a str,
    pub tech_lines: &'a [String],
    pub tech_open: bool,
    pub more_open: bool,
    pub submitting: bool,
    pub immediate_choices: &'a [GateChoiceVm],
    pub disclosure_choices: &'a [GateDisclosureChoiceVm],
    /// 测试 id 前缀，例如 `gate-{id}`。
    pub test_id_prefix: &'a str,
    /// 可选输入区（由 Presenter 注入 labeled field）。
    pub input_slot: Option<AnyElement>,
    /// 可选错误提示。
    pub error_slot: Option<AnyElement>,
}

/// 前缀放行预览芯片（更多授权行复用）。
pub fn gate_prefix_chip(preview_text: impl Into<SharedString>, test_id: &str) -> View {
    let preview_text: SharedString = preview_text.into();
    view()
        .test_id(test_id)
        .self_start()
        .px(Space::Md.to_points())
        .py(Metric::InsetBadge.points())
        .rounded(Metric::CornerCompact.points())
        .bg(Paint::Warning.color().opacity(0.14))
        .border(Metric::StrokeOutline.points())
        .border_color(Paint::Warning.color().opacity(0.35))
        .child(
            text(preview_text)
                .text_size(Metric::TypeCaption.points())
                .font_family("SF Mono, Menlo, monospace")
                .font_weight(FontWeight::MEDIUM)
                .text_color(Paint::Warning.color()),
        )
}

/// 渲染门禁裁决卡主体（组合 L1/L2，不含业务 Store）。
pub fn gate_approval_card(
    props: GateApprovalCardProps<'_>,
    on_choose: impl Fn(String) + Clone + 'static,
    on_toggle_tech: impl Fn() + 'static,
    on_toggle_more: impl Fn() + 'static,
) -> View {
    let prefix = props.test_id_prefix.to_string();
    let tech_open = props.tech_open;
    let more_open = props.more_open;
    let submitting = props.submitting;
    let title = props.title.to_string();
    let risk_label = props.risk_label.to_string();
    let risk_tone = props.risk_tone.to_string();
    let summary = props.summary.to_string();
    let tech_lines: Vec<String> = props.tech_lines.to_vec();
    let immediate = props.immediate_choices.to_vec();
    let disclosure = props.disclosure_choices.to_vec();
    let input_slot = props.input_slot;
    let error_slot = props.error_slot;

    let tech_tid = format!("{prefix}-tech-toggle");
    let tech_panel_tid = format!("{prefix}-tech-panel");
    let more_tid = format!("{prefix}-more-options");
    let more_menu_tid = format!("{prefix}-more-menu");

    let mut root = card()
        .w_full()
        .bg(t::gate_card_bg())
        .border_color(Paint::Warning.color().opacity(0.36))
        .p(Metric::InsetSection.points())
        .flex_col()
        .gap(Metric::InsetField.points())
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(Space::Md.to_points())
                .child(
                    view()
                        .flex_1()
                        .flex_row()
                        .items_center()
                        .gap(Space::Md.to_points())
                        .child(k::pill(risk_label, &risk_tone))
                        .child(
                            text(if title.is_empty() {
                                "门禁审批请求".to_string()
                            } else {
                                title
                            })
                            .text_size(Metric::TypeBody.points())
                            .font_weight(FontWeight::BOLD)
                            .text_color(Paint::Body.color()),
                        ),
                )
                .child(
                    k::interactive_row(&tech_tid, on_toggle_tech)
                        .px(Space::Sm.to_points())
                        .py(Metric::InsetCompact.points())
                        .rounded(Metric::CornerCompact.points())
                        .expanded(move || Some(tech_open))
                        .hover(|s| s.bg(Paint::HoverSoft.color()))
                        .child(
                            text(if tech_open {
                                "技术详情 ▾"
                            } else {
                                "技术详情 ▸"
                            })
                            .text_size(Metric::TypeCaption.points())
                            .text_color(Paint::Hint.color()),
                        ),
                ),
        );

    if !summary.is_empty() {
        root = root.child(
            text(summary)
                .text_size(Metric::TypeEmphasis.points())
                .line_height(Metric::LineReading.points())
                .text_color(Paint::Secondary.color())
                .select_text(),
        );
    }

    if tech_open && !tech_lines.is_empty() {
        let mut panel = k::well()
            .w_full()
            .px(Metric::InsetPanel.points())
            .py(Space::Md.to_points())
            .flex_col()
            .gap(Space::Xs.to_points())
            .test_id(&tech_panel_tid);
        for line in tech_lines {
            panel = panel.child(
                text(line)
                    .text_size(Metric::TypeTimestamp.points())
                    .font_family("SF Mono, Menlo, monospace")
                    .text_color(Paint::Hint.color())
                    .select_text(),
            );
        }
        root = root.child(panel);
    }

    if let Some(input) = input_slot {
        root = root.child(input);
    }
    if let Some(err) = error_slot {
        root = root.child(err);
    }

    let on_choose_im = on_choose.clone();
    let mut immediate_row = view().flex_row().items_center().gap(Space::Md.to_points());
    for choice in immediate {
        let cid = choice.id.clone();
        let on_c = on_choose_im.clone();
        let tid = format!("{prefix}-{}", choice.id);
        immediate_row = immediate_row.child(k::btn(choice.label, choice.kind, &tid, move || {
            on_c(cid.clone());
        }));
    }
    if submitting {
        immediate_row = immediate_row.child(
            k::live_status().child(
                text("正在提交裁决…")
                    .text_size(Metric::TypeSmall.points())
                    .text_color(Paint::Warning.color()),
            ),
        );
    }

    let actions = view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(Metric::InsetField.points())
        .child(immediate_row)
        .child(if disclosure.is_empty() {
            view().into_element()
        } else {
            k::interactive_row(&more_tid, on_toggle_more)
                .px(Metric::InsetPanel.points())
                .py(Metric::InsetRow.points())
                .rounded(Metric::CornerInput.points())
                .bg(Paint::Button.color())
                .border(Metric::StrokeOutline.points())
                .border_color(Paint::Outline.color())
                .expanded(move || Some(more_open))
                .hover(|s| s.bg(Paint::ButtonHover.color()))
                .child(
                    text(if more_open {
                        "更多授权选项 ▴"
                    } else {
                        "更多授权选项 ▾"
                    })
                    .text_size(Metric::TypeLabel.points())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(Paint::Secondary.color()),
                )
                .into_element()
        });
    root = root.child(actions);

    if more_open && !disclosure.is_empty() {
        let mut menu = k::well()
            .w_full()
            .p(Space::Md.to_points())
            .flex_col()
            .gap(Space::Sm.to_points())
            .test_id(&more_menu_tid)
            .child(
                text("更宽泛的自动授权选项（请确认影响范围后选择）")
                    .text_size(Metric::TypeCaption.points())
                    .text_color(Paint::Hint.color()),
            );
        for choice in disclosure {
            let cid = choice.id.clone();
            let on_c = on_choose.clone();
            let tid = format!("{prefix}-{}", choice.id);
            let prefix_tid = format!("{prefix}-{}-prefixes", choice.id);
            let mut info_col = view()
                .flex_1()
                .flex_col()
                .gap(Space::Xs.to_points())
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(Space::Sm.to_points())
                        .child(
                            text(choice.label.clone())
                                .text_size(Metric::TypeLabel.points())
                                .text_color(Paint::Body.color()),
                        ),
                )
                .child(
                    text(choice.scope_hint.clone())
                        .text_size(Metric::TypeTimestamp.points())
                        .text_color(Paint::Hint.color()),
                );
            if !choice.rule_prefixes.is_empty() {
                let preview_text = format!("将放行前缀：{}", choice.rule_prefixes.join(" · "));
                info_col = info_col.child(gate_prefix_chip(preview_text, &prefix_tid));
            }
            menu = menu.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(Metric::InsetField.points())
                    .px(Metric::InsetField.points())
                    .py(Space::Md.to_points())
                    .rounded(Metric::CornerControl.points())
                    .bg(Paint::Panel.color())
                    .border(Metric::StrokeOutline.points())
                    .border_color(Paint::Divider.color())
                    .child(info_col)
                    .child(k::btn_small(choice.label, choice.kind, &tid, move || {
                        on_c(cid.clone());
                    })),
            );
        }
        root = root.child(menu);
    }

    root
}
