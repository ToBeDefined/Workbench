use crate::tokens as t;
use nsh_core::prelude::*;

pub fn notice_tone_prefix(tone: &str) -> &'static str {
    match tone {
        "ok" => "✓ 成功",
        "warn" => "! 警告",
        "bad" => "× 错误",
        _ => "i 提示",
    }
}

pub fn dot(hex: u32, size: f32) -> View {
    view()
        .size(px(size))
        .rounded_full()
        .bg(t::ac(hex))
        .flex_none()
}

pub fn dot_tone(tone: &str, size: f32) -> View {
    view()
        .size(px(size))
        .rounded_full()
        .bg(t::tone_color(tone))
        .flex_none()
        .transition_colors()
        .duration(200.0)
}

pub fn pill(label: impl IntoReactive<SharedString>, tone: &str) -> View {
    let tone_s = tone.to_string();
    let tone_c = tone_s.clone();
    view()
        .flex_row()
        .items_center()
        .px(px(t::spacing::MD))
        .py(px(t::spacing::XXS))
        .rounded_full()
        .bg(move || t::tone_bg(&tone_s))
        .flex_none()
        .child(
            text(label)
                .text_size(px(t::typography::SIZE_BADGE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || t::tone_color(&tone_c))
                .number_of_lines(1),
        )
}

pub fn pill_dynamic(
    label: impl IntoReactive<SharedString>,
    tone_fn: impl Fn() -> &'static str + 'static,
) -> View {
    let tf = std::rc::Rc::new(tone_fn);
    let tf_bg = tf.clone();
    let tf_fg = tf;
    view()
        .flex_row()
        .items_center()
        .px(px(t::spacing::MD))
        .py(px(t::spacing::XXS))
        .rounded_full()
        .bg(move || t::tone_bg(tf_bg()))
        .flex_none()
        .transition_colors()
        .duration(160.0)
        .child(
            text(label)
                .text_size(px(t::typography::SIZE_BADGE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || t::tone_color(tf_fg()))
                .number_of_lines(1),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_tone_prefix_maps_known_and_unknown_tones() {
        assert_eq!(notice_tone_prefix("ok"), "✓ 成功");
        assert_eq!(notice_tone_prefix("warn"), "! 警告");
        assert_eq!(notice_tone_prefix("bad"), "× 错误");
        assert_eq!(notice_tone_prefix("info"), "i 提示");
        assert_eq!(notice_tone_prefix("accent"), "i 提示");
        assert_eq!(notice_tone_prefix("cyan"), "i 提示");
        assert_eq!(notice_tone_prefix(""), "i 提示");
        assert_eq!(notice_tone_prefix("unknown-tone"), "i 提示");
    }
}
