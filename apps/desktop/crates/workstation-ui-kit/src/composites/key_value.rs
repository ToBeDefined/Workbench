use crate::primitives::text_label;
use crate::tokens as t;
use nsh_core::prelude::*;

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
