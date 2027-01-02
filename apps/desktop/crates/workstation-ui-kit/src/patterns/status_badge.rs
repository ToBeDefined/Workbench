use crate::tokens as t;
use nsh_core::prelude::*;

const STATUS_BADGE_BORDER_OPACITY: f32 = 0.22;

#[derive(Debug, Clone, Copy, PartialEq)]
struct StatusBadgeColors {
    bg: AdaptiveColor,
    border: AdaptiveColor,
    dot: AdaptiveColor,
    text: AdaptiveColor,
}

fn status_badge_colors(tone: &str) -> StatusBadgeColors {
    let fg = t::tone_color(tone);
    StatusBadgeColors {
        bg: t::tone_bg(tone),
        border: fg.opacity(STATUS_BADGE_BORDER_OPACITY),
        dot: fg,
        text: fg,
    }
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
        .bg(move || status_badge_colors(tf_bg()).bg)
        .border(px(1.0))
        .border_color(move || status_badge_colors(tf_bd()).border)
        .flex_none()
        .transition_colors()
        .duration(180.0)
        .child(
            view()
                .size(px(5.5))
                .rounded_full()
                .bg(move || status_badge_colors(tf_dot()).dot)
                .flex_none(),
        )
        .child(
            text(move || SharedString::from(label_fn()))
                .text_size(px(t::typography::SIZE_BADGE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || status_badge_colors(tf_col()).text)
                .number_of_lines(1),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_badge_colors_apply_border_opacity_and_match_dot_to_text() {
        for tone in ["ok", "warn", "bad", "info", "unknown"] {
            let colors = status_badge_colors(tone);
            assert_eq!(colors.dot, colors.text);
            assert_eq!(
                colors.border,
                colors.dot.opacity(STATUS_BADGE_BORDER_OPACITY)
            );
            assert_ne!(colors.bg, colors.text);
        }
    }

    #[test]
    fn status_badge_colors_distinguish_semantic_tones() {
        let ok = status_badge_colors("ok");
        let warn = status_badge_colors("warn");
        let bad = status_badge_colors("bad");
        assert_ne!(ok.text, warn.text);
        assert_ne!(warn.text, bad.text);
        assert_ne!(ok.text, bad.text);
    }
}
