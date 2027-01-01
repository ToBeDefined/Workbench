use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use std::sync::OnceLock;

pub fn icon_glyph(glyph: &str, color: AdaptiveColor, size: f32) -> Text {
    text(glyph.to_string())
        .text_size(px(size))
        .text_color(color)
        .w(px(size + 4.0))
        .text_center()
        .flex_none()
}

pub fn svg_icon(svg_markup: &str, size: f32) -> Svg {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let uri = format!(
        "data:image/svg+xml;base64,{}",
        STANDARD.encode(svg_markup.as_bytes())
    );
    svg(ImageSrc::from(uri)).w(px(size)).h(px(size)).flex_none()
}

static BRAND_MARK_URI: OnceLock<String> = OnceLock::new();
static BRAND_TILE_URI: OnceLock<String> = OnceLock::new();

fn cached_svg_uri(slot: &'static OnceLock<String>, svg_markup: &str) -> &'static str {
    use base64::{Engine, engine::general_purpose::STANDARD};
    slot.get_or_init(|| {
        format!(
            "data:image/svg+xml;base64,{}",
            STANDARD.encode(svg_markup.as_bytes())
        )
    })
    .as_str()
}

pub fn brand_mark(size: f32) -> Svg {
    svg(ImageSrc::from(cached_svg_uri(
        &BRAND_MARK_URI,
        include_str!("../../assets/logo-mark.svg"),
    )))
    .w(px(size))
    .h(px(size))
    .flex_none()
}

pub fn brand_tile(size: f32) -> Svg {
    svg(ImageSrc::from(cached_svg_uri(
        &BRAND_TILE_URI,
        include_str!("../../assets/logo-mark-on-tile.svg"),
    )))
    .w(px(size))
    .h(px(size))
    .flex_none()
}

pub fn icon_paths(name: &str, color_hex: &str) -> String {
    let inner = match name {
        "brand" => r#"<path d="M5 7l3.2 10L12 4l3.8 13L19 7" stroke-width="2.4"/>"#,
        "board" => {
            r#"<rect x="3" y="4" width="5" height="16" rx="1.5"/><rect x="10" y="4" width="5" height="12" rx="1.5"/><rect x="17" y="4" width="4" height="8" rx="1.5"/>"#
        }
        "pool" => {
            r#"<path d="M12 3l9 5-9 5-9-5 9-5z"/><path d="M3 13l9 5 9-5"/><path d="M3 17l9 5 9-5"/>"#
        }
        "mr" => {
            r#"<circle cx="6" cy="6" r="2.5"/><circle cx="6" cy="18" r="2.5"/><circle cx="18" cy="6" r="2.5"/><path d="M6 8.5v7M18 8.5v3a3 3 0 0 1-3 3H8.5"/>"#
        }
        "code" => r#"<path d="M8 7l-5 5 5 5M16 7l5 5-5 5M13.5 4l-3 16"/>"#,
        "workflow" => {
            r#"<circle cx="6" cy="5" r="2.3"/><circle cx="18" cy="5" r="2.3"/><circle cx="12" cy="19" r="2.3"/><path d="M7.3 6.8l3.4 10M16.7 6.8l-3.4 10M8.5 5h7"/>"#
        }
        "settings" => {
            r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/>"#
        }
        "sidebar" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M9 4v16"/>"#,
        "plus" => r#"<path d="M12 5v14M5 12h14"/>"#,
        "palette" => {
            r#"<rect x="3" y="3" width="7" height="7" rx="2"/><rect x="14" y="3" width="7" height="7" rx="2"/><rect x="3" y="14" width="7" height="7" rx="2"/><circle cx="17.5" cy="17.5" r="3.5"/>"#
        }
        "search" => r#"<circle cx="11" cy="11" r="7"/><path d="M20 20l-3.5-3.5"/>"#,
        "window" => {
            r#"<rect x="4" y="4" width="16" height="16" rx="3"/><path d="M14 10l6-6M15 4h5v5"/>"#
        }
        "shield" => {
            r#"<path d="M12 3l8 3v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V6l8-3z"/><path d="M9 12l2 2 4-4"/>"#
        }
        "terminal" => {
            r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M7 9l3 3-3 3M13 15h4"/>"#
        }
        "gate" => r#"<path d="M12 3l8 9-8 9-8-9 8-9z"/>"#,
        _ => r#"<circle cx="12" cy="12" r="8"/>"#,
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="{color_hex}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">{inner}</svg>"#
    )
}

pub fn muted_icon_paths_for_palette(name: &str, palette: crate::tokens::Palette) -> String {
    let color_hex = format!("#{:06X}", palette.text_muted);
    icon_paths(name, &color_hex)
}

pub fn muted_icon_paths(name: &str) -> String {
    muted_icon_paths_for_palette(name, crate::tokens::current())
}

pub fn themed_svg_icon(name: &str, size: f32) -> Svg {
    svg_icon(&muted_icon_paths(name), size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_paths_renders_valid_svg_markup() {
        let svg_str = icon_paths("gate", "#F2B44A");
        assert!(svg_str.starts_with("<svg "));
        assert!(svg_str.contains("stroke=\"#F2B44A\""));
        assert!(svg_str.ends_with("</svg>"));
    }

    #[test]
    fn icon_paths_falls_back_to_circle_for_unknown_name() {
        let svg_str = icon_paths("unknown-icon", "#FFFFFF");
        assert!(svg_str.contains("<circle cx=\"12\" cy=\"12\" r=\"8\"/>"));
    }

    #[test]
    fn muted_icon_paths_uses_palette_text_muted_stroke() {
        let dark_svg = muted_icon_paths_for_palette("sidebar", crate::tokens::PALETTE_GLACIER);
        assert!(dark_svg.contains("stroke=\"#99A9BC\""));

        let light_svg = muted_icon_paths_for_palette("search", crate::tokens::PALETTE_PORCELAIN);
        assert!(light_svg.contains("stroke=\"#4F5E73\""));
    }
}
