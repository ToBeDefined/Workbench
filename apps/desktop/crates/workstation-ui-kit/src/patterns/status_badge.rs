use crate::tokens as t;
use nsh_core::prelude::*;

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
