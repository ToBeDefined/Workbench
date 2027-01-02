use crate::primitives::text_label;
use crate::tokens as t;
use nsh_core::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq)]
struct KvRowLayout {
    py: f32,
    gap: f32,
    label_width: f32,
    text_size: f32,
    label_color: AdaptiveColor,
    value_color: AdaptiveColor,
}

fn kv_row_layout() -> KvRowLayout {
    KvRowLayout {
        py: t::spacing::XS,
        gap: t::spacing::LG,
        label_width: 110.0,
        text_size: t::typography::SIZE_MD,
        label_color: t::text_muted(),
        value_color: t::text(),
    }
}

pub fn kv_row(label: &str, value: impl IntoReactive<SharedString>) -> View {
    let layout = kv_row_layout();
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .py(px(layout.py))
        .gap(px(layout.gap))
        .child(
            text_label(label.to_string(), layout.text_size, layout.label_color)
                .w(px(layout.label_width))
                .flex_none(),
        )
        .child(
            text(value)
                .text_size(px(layout.text_size))
                .text_color(layout.value_color)
                .flex_1()
                .select_text(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kv_row_layout_uses_expected_spacing_width_and_distinct_colors() {
        let layout = kv_row_layout();
        assert_eq!(layout.py, t::spacing::XS);
        assert_eq!(layout.gap, t::spacing::LG);
        assert_eq!(layout.label_width, 110.0);
        assert_eq!(layout.text_size, t::typography::SIZE_MD);
        assert_ne!(layout.label_color, layout.value_color);
    }
}
