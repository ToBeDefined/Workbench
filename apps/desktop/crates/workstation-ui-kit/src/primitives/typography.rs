use crate::tokens as t;
use nsh_core::prelude::*;

pub fn sh(s: impl Into<String>) -> SharedString {
    s.into().into()
}

pub fn some_sh(s: impl Into<String>) -> Option<SharedString> {
    Some(SharedString::from(s.into()))
}

pub fn text_label(s: impl Into<SharedString>, size: f32, color: AdaptiveColor) -> Text {
    text(s.into())
        .text_size(px(size))
        .text_color(color)
        .line_height(px(size * t::typography::LINE_HEIGHT_NORMAL))
}

pub fn mono_label(s: impl Into<SharedString>, size: f32, color: AdaptiveColor) -> Text {
    text(s.into())
        .text_size(px(size))
        .text_color(color)
        .font_family(t::typography::FONT_MONO_COMPACT)
}

pub fn heading_level_for_size(size: f32) -> u32 {
    if size >= 15.0 {
        1
    } else if size >= 13.5 {
        2
    } else {
        3
    }
}

pub fn heading_level(s: impl Into<SharedString>, size: f32, level: u32) -> Text {
    text(s.into())
        .role(AccessibilityRole::Header)
        .accessibility_level(level)
        .text_size(px(size))
        .text_color(t::text())
        .font_weight(FontWeight::SEMIBOLD)
        .line_height(px(size * t::typography::LINE_HEIGHT_TIGHT))
}

pub fn heading(s: impl Into<SharedString>, size: f32) -> Text {
    heading_level(s, size, heading_level_for_size(size))
}

pub fn text_label_dyn(
    label: impl IntoReactive<SharedString>,
    size: f32,
    color: AdaptiveColor,
) -> Text {
    text(label)
        .text_size(px(size))
        .text_color(color)
        .font_weight(FontWeight::MEDIUM)
        .line_height(px(size * t::typography::LINE_HEIGHT_SNUG))
}

pub fn kbd_hint(label: &str) -> View {
    view()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(t::radii::CHIP))
        .bg(t::hover_tint(0.05))
        .border(px(1.0))
        .border_color(t::hairline())
        .flex_none()
        .child(mono_label(
            label.to_string(),
            t::typography::SIZE_XS,
            t::text_muted(),
        ))
}

pub fn field_label(label: impl Into<SharedString>) -> Text {
    text(label.into())
        .text_size(px(t::typography::SIZE_SM))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t::text_sec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_string_helpers_preserve_text() {
        assert_eq!(sh("workstation").as_ref(), "workstation");
        assert_eq!(some_sh("ready").as_deref(), Some("ready"));
    }

    #[test]
    fn heading_level_maps_font_sizes_to_semantic_outline() {
        assert_eq!(heading_level_for_size(18.0), 1);
        assert_eq!(heading_level_for_size(15.0), 1);
        assert_eq!(heading_level_for_size(14.9), 2);
        assert_eq!(heading_level_for_size(14.0), 2);
        assert_eq!(heading_level_for_size(13.5), 2);
        assert_eq!(heading_level_for_size(13.4), 3);
        assert_eq!(heading_level_for_size(12.0), 3);
    }

    #[test]
    fn typography_builders_construct_semantic_labels_and_headings() {
        let _ = text_label("Body", 12.0, t::text());
        let _ = mono_label("code()", 11.0, t::text_sec());
        let _ = heading("Main Title", 16.0);
        let _ = heading_level("Section", 14.0, 2);
        let _ = text_label_dyn("Dynamic", 12.0, t::text_muted());
        let _ = kbd_hint("⌘K");
        let _ = field_label("Timeout");
    }
}
