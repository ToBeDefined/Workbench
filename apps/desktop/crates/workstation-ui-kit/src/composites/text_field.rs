use crate::primitives::{field_label, live_alert, text_label};
use crate::tokens as t;
use nsh_core::AccessibilityState;
use nsh_core::prelude::*;
use std::rc::Rc;

const TEXT_FIELD_SELECTION_OPACITY: f32 = 0.28;

#[derive(Debug, Clone, Copy, PartialEq)]
struct TextFieldConfig {
    multiline: bool,
    height: f32,
    pad_x: f32,
    pad_y: f32,
    bg: AdaptiveColor,
    text_color: AdaptiveColor,
    placeholder_color: Hsla,
    caret_color: Hsla,
    selection_color: Hsla,
    text_size: f32,
    radius: f32,
    border_width: f32,
    border_color: AdaptiveColor,
    hover_border_color: AdaptiveColor,
    focus_border_color: AdaptiveColor,
    focus_ring_width: f32,
    transition_duration_ms: f32,
}

fn text_field_config(multiline: bool, height: f32) -> TextFieldConfig {
    let palette = t::current();
    TextFieldConfig {
        multiline,
        height,
        pad_x: 11.0,
        pad_y: t::spacing::MD,
        bg: t::ac(palette.well),
        text_color: t::ac(palette.text),
        placeholder_color: t::hsla(palette.text_muted),
        caret_color: t::hsla(palette.accent),
        selection_color: t::hsla_op(palette.accent, TEXT_FIELD_SELECTION_OPACITY),
        text_size: t::typography::SIZE_BASE,
        radius: t::radii::INPUT,
        border_width: 1.0,
        border_color: t::ac(palette.border),
        hover_border_color: t::ac(palette.accent_soft),
        focus_border_color: t::ac(palette.focus_ring),
        focus_ring_width: t::FOCUS_RING_INPUT_WIDTH_PX,
        transition_duration_ms: 160.0,
    }
}

fn inline_text_field_multiline() -> bool {
    false
}

fn text_field_inner_on_change(
    label: impl IntoReactive<SharedString>,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    height: f32,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    let cfg = text_field_config(multiline, height);
    nsh_base::input()
        .label(label)
        .value(value)
        .placeholder(placeholder.to_string())
        .on_change(on_change)
        .multiline(cfg.multiline)
        .w_full()
        .h(px(cfg.height))
        .px(px(cfg.pad_x))
        .py(px(cfg.pad_y))
        .bg(cfg.bg)
        .text_color(cfg.text_color)
        .placeholder_color(cfg.placeholder_color)
        .caret_color(cfg.caret_color)
        .selection_color(cfg.selection_color)
        .text_size(px(cfg.text_size))
        .rounded(px(cfg.radius))
        .border(px(cfg.border_width))
        .border_color(cfg.border_color)
        .transition_all()
        .duration(cfg.transition_duration_ms)
        .hover(move |s| s.border_color(cfg.hover_border_color))
        .focus(move |s| {
            s.border_color(cfg.focus_border_color)
                .ring(px(cfg.focus_ring_width))
                .ring_color(cfg.focus_border_color)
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
            text_field_inner(
                label,
                value,
                placeholder,
                test_id,
                inline_text_field_multiline(),
                height,
            )
            .flex_1()
            .min_w(px(0.0)),
        )
}

/// Labeled text field with reactive validation state, non-color error indicator (`⚠`),
/// error border styling, and programmatic `invalid` + `accessibility_description` semantics
/// (WCAG 2.2 SC 1.4.1, SC 3.3.1, SC 4.1.2).
pub fn validated_text_field(
    label: &str,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    height: f32,
    invalid: impl Fn() -> bool + 'static,
    error_message: impl Into<SharedString>,
) -> View {
    validated_text_field_on_change(
        label,
        value,
        placeholder,
        test_id,
        height,
        move |s: &str| value.set(s.to_string()),
        (invalid, error_message),
    )
}

fn validated_field_border_color(invalid: bool) -> AdaptiveColor {
    if invalid { t::bad() } else { t::border() }
}

fn validated_field_a11y_state(invalid: bool) -> AccessibilityState {
    AccessibilityState {
        invalid,
        ..Default::default()
    }
}

fn validated_field_description(
    invalid: bool,
    error_message: &SharedString,
) -> Option<SharedString> {
    if invalid {
        Some(error_message.clone())
    } else {
        None
    }
}

fn validated_field_error_text(error_message: &str) -> String {
    format!("⚠ {error_message}")
}

/// Variant of [`validated_text_field`] accepting a custom `on_change` callback.
pub fn validated_text_field_on_change(
    label: &str,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    height: f32,
    on_change: impl Fn(&str) + 'static,
    validation: (impl Fn() -> bool + 'static, impl Into<SharedString>),
) -> View {
    let (invalid, error_message) = validation;
    let inv = Rc::new(invalid);
    let inv_bd = inv.clone();
    let inv_state = inv.clone();
    let inv_desc = inv.clone();
    let inv_msg = inv;
    let err_s: SharedString = error_message.into();
    let err_desc = err_s.clone();
    let err_visible = validated_field_error_text(&err_s);

    let input = text_field_inner_on_change(
        label.to_string(),
        value,
        placeholder,
        test_id,
        false,
        height,
        on_change,
    )
    .border_color(move || validated_field_border_color(inv_bd()))
    .accessibility_state(move || validated_field_a11y_state(inv_state()))
    .optional_accessibility_description(move || validated_field_description(inv_desc(), &err_desc));

    view()
        .w_full()
        .flex_col()
        .gap(px(4.0))
        .child(field_label(label.to_string()))
        .child(input)
        .child(live_alert().w_full().child(when(
            move || inv_msg(),
            move || text_label(err_visible.clone(), 10.5, t::bad()).into_element(),
        )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_field_config_sets_dimensions_and_focus_ring_defaults() {
        let single = text_field_config(false, 36.0);
        assert!(!single.multiline);
        assert_eq!(single.height, 36.0);
        assert_eq!(single.pad_x, 11.0);
        assert_eq!(single.pad_y, t::spacing::MD);
        assert_eq!(single.text_size, t::typography::SIZE_BASE);
        assert_eq!(single.radius, t::radii::INPUT);
        assert_eq!(single.border_width, 1.0);
        assert_eq!(single.focus_ring_width, t::FOCUS_RING_INPUT_WIDTH_PX);
        assert_eq!(single.transition_duration_ms, 160.0);
        assert!((single.selection_color.a - TEXT_FIELD_SELECTION_OPACITY).abs() < 1e-6);

        let multi = text_field_config(true, 120.0);
        assert!(multi.multiline);
        assert_eq!(multi.height, 120.0);
    }

    #[test]
    fn inline_text_field_is_always_single_line() {
        assert!(!inline_text_field_multiline());
    }

    #[test]
    fn validated_field_helpers_reflect_valid_and_invalid_states() {
        let err = SharedString::from("请输入有效正整数");
        assert_ne!(
            validated_field_border_color(true),
            validated_field_border_color(false)
        );
        assert!(validated_field_a11y_state(true).invalid);
        assert!(!validated_field_a11y_state(false).invalid);
        assert_eq!(validated_field_description(true, &err), Some(err.clone()));
        assert_eq!(validated_field_description(false, &err), None);
        assert_eq!(validated_field_error_text(&err), "⚠ 请输入有效正整数");
    }

    #[test]
    fn validated_text_field_builders_construct_under_reactive_runtime() {
        let rt = nsh_core::element::reactive::Runtime::default();
        let _guard = rt.enter();
        let val = signal(String::from("30"));
        let _ = validated_text_field(
            "超时（秒）",
            val,
            "例如 60",
            "field-timeout",
            34.0,
            || false,
            "无效超时",
        );
        let _ = validated_text_field_on_change(
            "超时（秒）",
            val,
            "例如 60",
            "",
            34.0,
            |_| {},
            (|| true, "请输入正整数"),
        );
    }
}
