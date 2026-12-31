use crate::primitives::{BtnKind, brand_tile, card, heading, icon_button, icon_glyph, text_label};
use crate::tokens as t;
use nsh_core::prelude::*;
use std::sync::Arc;

pub fn empty_state(_icon: &str, title: &str, subtitle: &str) -> View {
    view()
        .flex_1()
        .min_h(px(220.0))
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .py(px(30.0))
        .child(brand_tile(46.0))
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
                            .bg(t::ac(0x000000).opacity(0.62))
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
