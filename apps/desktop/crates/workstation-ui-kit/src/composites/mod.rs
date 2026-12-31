use crate::primitives::{field_label, text_label};
use crate::tokens as t;
use nsh_core::prelude::*;
use std::sync::Arc;

fn text_field_inner(
    label: &str,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    height: f32,
) -> Input {
    nsh_base::input()
        .label(label.to_string())
        .value(value)
        .placeholder(placeholder.to_string())
        .on_change(move |s: &str| value.set(s.to_string()))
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

pub fn select_pills(
    options: &[(&str, &str)],
    selected: Signal<String>,
    on_change: impl Fn(String) + 'static,
    test_prefix: &str,
) -> View {
    let opts: Vec<(String, String)> = options
        .iter()
        .map(|(v, l)| (v.to_string(), l.to_string()))
        .collect();
    let on_change = Arc::new(on_change);
    let mut row = view()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .p(px(3.0))
        .rounded(px(t::radii::CARD_SM))
        .bg(t::track_bg())
        .border(px(1.0))
        .border_color(t::hairline());

    let mut kids: Vec<AnyElement> = Vec::new();
    for (v, l) in opts {
        let v2 = v.clone();
        let v_bg = v.clone();
        let v_sel = v.clone();
        let l2 = l.clone();
        let cb = on_change.clone();
        let tid = if test_prefix.is_empty() {
            String::new()
        } else {
            format!("{test_prefix}{v}")
        };
        let item = nsh_base::button()
            .px(px(10.0))
            .py(px(t::spacing::XS))
            .rounded(px(7.5))
            .cursor_pointer()
            .selected(move || selected.get() == v_sel)
            .bg(move || {
                if selected.get() == v_bg {
                    t::seg_active()
                } else {
                    t::hover_tint(0.0)
                }
            })
            .transition_all()
            .duration(150.0)
            .ease_bezier(0.23, 1.0, 0.32, 1.0)
            .focus_visible(|s| {
                s.ring(px(t::FOCUS_RING_WIDTH_PX))
                    .ring_color(t::focus_ring())
                    .border_color(t::focus_ring())
            })
            .active(|s| s.scale(0.97))
            .on_press(move || cb(v.clone()))
            .child(
                text(l2)
                    .text_size(px(t::typography::SIZE_SM))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || {
                        if selected.get() == v2 {
                            t::accent_soft()
                        } else {
                            t::text_muted()
                        }
                    }),
            );
        let item = if tid.is_empty() {
            item
        } else {
            item.test_id(&tid)
        };
        kids.push(item.into_element());
    }
    row = row.children(kids);
    row
}

pub fn select_pills_dynamic(
    options_fn: impl Fn() -> Vec<(String, String)> + 'static,
    selected: Signal<String>,
    on_change: impl Fn(String) + 'static,
    test_prefix: &str,
) -> View {
    let on_change = Arc::new(on_change);
    let prefix = test_prefix.to_string();
    view()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .p(px(3.0))
        .rounded(px(t::radii::CARD_SM))
        .bg(t::track_bg())
        .border(px(1.0))
        .border_color(t::hairline())
        .child(each(
            options_fn,
            |opt: &(String, String)| format!("{}|{}", opt.0, opt.1),
            move |opt: ReadSignal<(String, String)>, _idx: ReadSignal<usize>| -> AnyElement {
                let (v, l) = opt.get();
                let v2 = v.clone();
                let v_bg = v.clone();
                let v_sel = v.clone();
                let cb = on_change.clone();
                let tid = if prefix.is_empty() {
                    String::new()
                } else {
                    format!("{prefix}{v}")
                };
                let item = nsh_base::button()
                    .px(px(10.0))
                    .py(px(t::spacing::XS))
                    .rounded(px(7.5))
                    .cursor_pointer()
                    .selected(move || selected.get() == v_sel)
                    .bg(move || {
                        if selected.get() == v_bg {
                            t::seg_active()
                        } else {
                            t::hover_tint(0.0)
                        }
                    })
                    .transition_all()
                    .duration(150.0)
                    .ease_bezier(0.23, 1.0, 0.32, 1.0)
                    .focus_visible(|s| {
                        s.ring(px(t::FOCUS_RING_WIDTH_PX))
                            .ring_color(t::focus_ring())
                            .border_color(t::focus_ring())
                    })
                    .active(|s| s.scale(0.97))
                    .on_press(move || cb(v.clone()))
                    .child(
                        text(l)
                            .text_size(px(t::typography::SIZE_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || {
                                if selected.get() == v2 {
                                    t::accent_soft()
                                } else {
                                    t::text_muted()
                                }
                            }),
                    );
                let item = if tid.is_empty() {
                    item
                } else {
                    item.test_id(&tid)
                };
                item.into_element()
            },
        ))
}

pub fn kv_row(label: &str, value: impl IntoReactive<SharedString>) -> View {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .py(px(t::spacing::XS))
        .gap(px(t::spacing::LG))
        .child(
            text_label(label.to_string(), t::typography::SIZE_MD, t::text_muted())
                .w(px(110.0))
                .flex_none(),
        )
        .child(
            text(value)
                .text_size(px(t::typography::SIZE_MD))
                .text_color(t::text())
                .flex_1()
                .select_text(),
        )
}
