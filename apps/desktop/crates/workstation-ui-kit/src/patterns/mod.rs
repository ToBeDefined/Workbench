use crate::primitives::{
    BtnKind, brand_tile, btn_small, card, heading, icon_button, icon_glyph, text_label,
};
use crate::tokens as t;
use nsh_core::prelude::*;
use std::sync::Arc;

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
        .child(heading(title.to_string(), t::typography::SIZE_LG))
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
    let v = view()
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
    view()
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

#[allow(clippy::too_many_arguments)]
pub fn state_panel(
    state_fn: impl Fn() -> PanelState + 'static,
    loading_label: &str,
    loading_test_id: &str,
    empty_view: impl Fn() -> AnyElement + 'static,
    retry_test_id: &str,
    on_retry: impl Fn() + 'static,
    ready_view: impl Fn() -> AnyElement + 'static,
) -> AnyElement {
    let state_fn = Arc::new(state_fn);
    let empty_view = Arc::new(empty_view);
    let on_retry = Arc::new(on_retry);
    let ready_view = Arc::new(ready_view);
    let loading_lbl = loading_label.to_string();
    let loading_tid = loading_test_id.to_string();
    let retry_tid = retry_test_id.to_string();

    let s_load = state_fn.clone();
    let s_err_cond = state_fn.clone();
    let s_err_msg = state_fn.clone();
    let s_empty = state_fn.clone();
    let s_ready = state_fn;

    view()
        .flex_1()
        .h_full()
        .w_full()
        .child(when(
            move || matches!(s_load(), PanelState::Loading),
            move || loading_state(&loading_lbl, &loading_tid).into_element(),
        ))
        .child(when(
            move || matches!(s_err_cond(), PanelState::Error(_)),
            move || {
                let msg = match s_err_msg() {
                    PanelState::Error(e) => e,
                    _ => String::new(),
                };
                let cb = on_retry.clone();
                error_state("加载失败", msg, "重试", &retry_tid, move || cb()).into_element()
            },
        ))
        .child(when(
            move || matches!(s_empty(), PanelState::Empty | PanelState::Idle),
            move || empty_view(),
        ))
        .child(when(
            move || matches!(s_ready(), PanelState::Ready),
            move || ready_view(),
        ))
        .into_element()
}

pub fn modal_card(
    open: impl IntoReactive<bool>,
    test_id: &str,
    width: f32,
    max_height: f32,
    on_dismiss: impl Fn() + 'static,
    body: impl Fn() -> AnyElement + 'static,
) -> AnyElement {
    let body = Arc::new(body);
    let on_dismiss = Arc::new(on_dismiss);
    let test_id_s = test_id.to_string();
    let backdrop_tid = format!("{test_id}-backdrop");
    when(open, move || {
        let body = body.clone();
        let on_dismiss = on_dismiss.clone();
        let m = motion().entering(MotionPreset::ZoomIn);
        nsh_base::dialog()
            .close_on_escape(false)
            .auto_focus(true)
            .child(
                view()
                    .absolute()
                    .inset(px(0.0))
                    .w_full()
                    .h_full()
                    .z_index(2000)
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .child(
                        view()
                            .absolute()
                            .inset(px(0.0))
                            .w_full()
                            .h_full()
                            .bg(t::modal_scrim())
                            .test_id(&backdrop_tid)
                            .on_press(move || on_dismiss()),
                    )
                    .child(
                        card()
                            .w(px(width))
                            .max_w(px(width))
                            .max_h(px(max_height))
                            .z_index(1)
                            .bg(t::modal_bg())
                            .border_color(t::modal_border())
                            .rounded(px(t::radii::MODAL))
                            .shadow_2xl()
                            .overflow_hidden()
                            .bind_motion(&m)
                            .child(body()),
                    )
                    .test_id(&test_id_s),
            )
            .into_element()
    })
    .into_element()
}

pub fn modal_header(
    title: &str,
    subtitle: &str,
    close: impl Fn() + 'static,
    test_id: &str,
) -> View {
    let close_label = format!("关闭 {}", title);
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(22.0))
        .py(px(t::spacing::XL))
        .border_b(px(1.0))
        .border_color(t::hairline())
        .child(
            view()
                .flex_col()
                .gap(px(3.0))
                .child(heading(title.to_string(), t::typography::SIZE_XL))
                .when(!subtitle.is_empty(), |v| {
                    v.child(text_label(
                        subtitle.to_string(),
                        t::typography::SIZE_MD,
                        t::text_muted(),
                    ))
                }),
        )
        .child(icon_button(
            Some(icon_glyph("✕", t::text_sec(), t::typography::SIZE_MD).into_element()),
            "关闭",
            close_label,
            BtnKind::Ghost,
            test_id,
            close,
        ))
}

/// Pure status badge pattern decoupled from domain status enums/strings.
/// Callers provide reactive `tone_fn` and `label_fn` closures.
pub fn status_badge_dynamic(
    tone_fn: impl Fn() -> &'static str + 'static,
    label_fn: impl Fn() -> String + 'static,
) -> View {
    let tf = std::rc::Rc::new(tone_fn);
    let tf_bg = tf.clone();
    let tf_bd = tf.clone();
    let tf_dot = tf.clone();
    let tf_col = tf;
    view()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .px(px(t::spacing::MD))
        .py(px(2.5))
        .rounded_full()
        .bg(move || t::tone_bg(tf_bg()))
        .border(px(1.0))
        .border_color(move || t::tone_color(tf_bd()).opacity(0.22))
        .flex_none()
        .transition_colors()
        .duration(180.0)
        .child(
            view()
                .size(px(5.5))
                .rounded_full()
                .bg(move || t::tone_color(tf_dot()))
                .flex_none(),
        )
        .child(
            text(move || SharedString::from(label_fn()))
                .text_size(px(t::typography::SIZE_BADGE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || t::tone_color(tf_col()))
                .number_of_lines(1),
        )
}
