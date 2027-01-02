//! L3 时间线用户回合气泡：纯 Props，零 Store。

use crate::ui_kit::{Metric, Paint};
use nsh_core::prelude::*;

/// 用户消息气泡的纯展示入参。
pub struct TimelineUserCardProps<Title, Body>
where
    Title: IntoReactive<SharedString> + 'static,
    Body: IntoReactive<SharedString> + 'static,
{
    pub title: Title,
    pub body: Body,
}

/// 右对齐用户回合卡片（与 task_workspace timeline 既有视觉对齐）。
pub fn timeline_user_card<Title, Body>(props: TimelineUserCardProps<Title, Body>) -> View
where
    Title: IntoReactive<SharedString> + 'static,
    Body: IntoReactive<SharedString> + 'static,
{
    view()
        .max_w(Metric::WidthDialog.points())
        .bg(Paint::ActionTint.color())
        .border(Metric::StrokeOutline.points())
        .border_color(Paint::Action.color().opacity(0.24))
        .rounded(Metric::CornerModal.points())
        .border_curve(BorderCurve::Continuous)
        .px(Metric::InsetSection.points())
        .py(Metric::InsetField.points())
        .flex_col()
        .gap(Metric::InsetDense.points())
        .child(
            text(props.title)
                .text_size(Metric::TypeCaption.points())
                .text_color(Paint::ActionSurface.color())
                .line_height(Metric::LineCompact.points()),
        )
        .child(
            text(props.body)
                .text_size(Metric::TypeBody.points())
                .line_height(Metric::LineHeading.points())
                .text_color(Paint::Body.color())
                .select_text(),
        )
}
