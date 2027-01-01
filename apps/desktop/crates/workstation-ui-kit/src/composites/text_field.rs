use crate::primitives::field_label;
use crate::tokens as t;
use nsh_core::prelude::*;

fn text_field_inner_on_change(
    label: impl IntoReactive<SharedString>,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    height: f32,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    nsh_base::input()
        .label(label)
        .value(value)
        .placeholder(placeholder.to_string())
        .on_change(on_change)
        .multiline(multiline)
        .w_full()
        .h(px(height))
        .px(px(11.0))
        .py(px(t::spacing::MD))
        .bg(t::well())
        .text_color(t::text())
        .placeholder_color(t::hsla(t::current().text_muted))
        .caret_color(t::hsla(t::current().accent))
        .selection_color(t::hsla_op(t::current().accent, 0.28))
        .text_size(px(t::typography::SIZE_BASE))
        .rounded(px(t::radii::INPUT))
        .border(px(1.0))
        .border_color(t::border())
        .transition_all()
        .duration(160.0)
        .hover(|s| s.border_color(t::accent_soft()))
        .focus(|s| {
            s.border_color(t::focus_ring())
                .ring(px(t::FOCUS_RING_INPUT_WIDTH_PX))
                .ring_color(t::focus_ring())
        })
        .test_id(test_id)
}

fn text_field_inner(
    label: &str,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    height: f32,
) -> Input {
    text_field_inner_on_change(
        label.to_string(),
        value,
        placeholder,
        test_id,
        multiline,
        height,
        move |s: &str| value.set(s.to_string()),
    )
}

/// Callback-driven text field for pure-MVI views that dispatch intents
/// instead of mutating a `Signal<String>` directly. Requires an explicit
/// programmatic label (static or reactive) for assistive technologies.
pub fn text_field_on_change(
    label: impl IntoReactive<SharedString>,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    height: f32,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    text_field_inner_on_change(
        label,
        value,
        placeholder,
        test_id,
        multiline,
        height,
        on_change,
    )
}

/// Callback-driven labeled text field for pure-MVI views. Renders a persistent
/// visible `field_label` above the input and associates the same text as its
/// programmatic accessible label.
pub fn labeled_text_field_on_change(
    label: &str,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    height: f32,
    on_change: impl Fn(&str) + 'static,
) -> View {
    view()
        .w_full()
        .flex_col()
        .gap(px(5.0))
        .child(field_label(label.to_string()))
        .child(text_field_inner_on_change(
            label.to_string(),
            value,
            placeholder,
            test_id,
            multiline,
            height,
            on_change,
        ))
}

pub fn labeled_text_field(
    label: &str,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    height: f32,
) -> View {
    labeled_text_field_with(label, value, placeholder, test_id, multiline, height, |i| i)
}

pub fn labeled_text_field_with(
    label: &str,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    height: f32,
    configure: impl FnOnce(Input) -> Input,
) -> View {
    view()
        .w_full()
        .flex_col()
        .gap(px(5.0))
        .child(field_label(label.to_string()))
        .child(configure(text_field_inner(
            label,
            value,
            placeholder,
            test_id,
            multiline,
            height,
        )))
}

pub fn labeled_text_field_inline(
    label: &str,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    height: f32,
) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(t::spacing::SM))
        .child(field_label(label.to_string()).flex_none())
        .child(
            text_field_inner(label, value, placeholder, test_id, false, height)
                .flex_1()
                .min_w(px(0.0)),
        )
}
