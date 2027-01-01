use crate::primitives::{
    BtnKind, brand_tile, btn_small, heading_level, live_alert, live_status, text_label,
};
use crate::tokens as t;
use nsh_core::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelState {
    Idle,
    Loading,
    Ready,
    Empty,
    Error(String),
}

pub fn empty_state(_icon: &str, title: &str, subtitle: &str) -> View {
    view()
        .flex_1()
        .min_h(px(180.0))
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .py(px(28.0))
        .px(px(16.0))
        .child(brand_tile(42.0))
        .child(heading_level(title.to_string(), t::typography::SIZE_LG, 2))
        .child(
            text_label(
                subtitle.to_string(),
                t::typography::SIZE_MD,
                t::text_muted(),
            )
            .text_center(),
        )
}

pub fn empty_state_with_action(
    icon: &str,
    title: &str,
    subtitle: &str,
    action_label: &str,
    action_kind: BtnKind,
    action_test_id: &str,
    on_action: impl Fn() + 'static,
) -> View {
    empty_state(icon, title, subtitle).child(view().pt(px(4.0)).child(btn_small(
        action_label.to_string(),
        action_kind,
        action_test_id,
        on_action,
    )))
}

pub fn loading_state(label: &str, test_id: &str) -> View {
    let v = live_status()
        .flex_1()
        .min_h(px(160.0))
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .py(px(28.0))
        .px(px(16.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    view()
                        .size(px(8.0))
                        .rounded_full()
                        .bg(t::accent())
                        .animate_pulse(),
                )
                .child(text_label(
                    label.to_string(),
                    t::typography::SIZE_BASE,
                    t::text_sec(),
                )),
        )
        .child(
            view()
                .w(px(220.0))
                .h(px(6.0))
                .rounded_full()
                .bg(t::chip_bg())
                .animate_pulse(),
        );
    if test_id.is_empty() {
        v
    } else {
        v.test_id(test_id)
    }
}

pub fn error_state(
    title: &str,
    detail: impl Into<SharedString>,
    retry_label: &str,
    retry_test_id: &str,
    on_retry: impl Fn() + 'static,
) -> View {
    live_alert()
        .flex_1()
        .min_h(px(160.0))
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .py(px(24.0))
        .px(px(20.0))
        .child(
            view()
                .max_w(px(480.0))
                .p(px(16.0))
                .rounded(px(t::radii::CARD))
                .bg(t::bad().opacity(0.08))
                .border(px(1.0))
                .border_color(t::bad().opacity(0.32))
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(text_label(
                    title.to_string(),
                    t::typography::SIZE_BASE,
                    t::bad(),
                ))
                .child(
                    text_label(detail.into(), t::typography::SIZE_SM, t::text_sec()).text_center(),
                )
                .child(btn_small(
                    retry_label.to_string(),
                    BtnKind::Secondary,
                    retry_test_id,
                    on_retry,
                )),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_state_variants_compare_for_equality() {
        assert_eq!(PanelState::Idle, PanelState::Idle);
        assert_eq!(PanelState::Loading, PanelState::Loading);
        assert_eq!(PanelState::Ready, PanelState::Ready);
        assert_eq!(PanelState::Empty, PanelState::Empty);
        assert_eq!(
            PanelState::Error("timeout".to_string()),
            PanelState::Error("timeout".to_string())
        );
        assert_ne!(PanelState::Loading, PanelState::Ready);
    }
}
