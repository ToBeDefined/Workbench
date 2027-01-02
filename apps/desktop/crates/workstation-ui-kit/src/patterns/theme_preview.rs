//! 主题色板预览控件：把视图侧的 `t::ac` / `palettes` 耦合收进 ui-kit。
use crate::heading;
use crate::layout::{Metric, Paint, Space};
use crate::mono_label;
use crate::text_label;
use crate::tokens::{self as t, Palette};
use nsh_core::prelude::*;

/// 当前主题显示名；未知 id 回落默认中文名。
pub fn theme_display_name(id: &str) -> &'static str {
    t::palette_by_id(id).map(|p| p.name).unwrap_or("冰川青蓝")
}

/// 全部内置色板预设（浅色 + 深色）。
pub fn theme_presets() -> &'static [Palette] {
    t::palettes()
}

/// 色板色值色点（主题行底部 swatch）。
pub fn theme_swatch_dot(hex: u32) -> View {
    view()
        .w(Metric::WidthIcon.points())
        .h(Metric::InsetSection.points())
        .rounded_full()
        .bg(t::ac(hex))
        .border(Metric::StrokeOutline.points())
        .border_color(Paint::Divider.color())
        .flex_none()
}

/// 主题行左侧迷你 UI 预览：侧栏 + 画布 + 门禁条示意。
pub fn theme_mini_preview(p: &Palette) -> View {
    view()
        .w(Metric::WidthThemePreview.points())
        .h(Metric::HeightThemePreview.points())
        .rounded(Metric::CornerInput.points())
        .overflow_hidden()
        .border(Metric::StrokeOutline.points())
        .border_color(t::ac(p.border))
        .bg(t::ac(p.bg_side))
        .flex_row()
        .flex_none()
        .child(
            view()
                .w(Metric::InsetHero.points())
                .h_full()
                .bg(t::ac(p.bg_side))
                .p(Metric::InsetDense.points())
                .flex_col()
                .gap(Space::Xs.to_points())
                .child(
                    view()
                        .w(Metric::WidthAction.points())
                        .h(Metric::InsetCompact.points())
                        .rounded(Metric::StrokeFocus.points())
                        .bg(t::ac(p.accent)),
                )
                .child(
                    view()
                        .w(Metric::WidthThemePreviewRailWide.points())
                        .h(Metric::InsetCompact.points())
                        .rounded(Metric::StrokeFocus.points())
                        .bg(t::ac(p.text_muted))
                        .opacity(0.5),
                )
                .child(
                    view()
                        .w(Metric::WidthThemePreviewRail.points())
                        .h(Metric::InsetCompact.points())
                        .rounded(Metric::StrokeFocus.points())
                        .bg(t::ac(p.text_muted))
                        .opacity(0.35),
                ),
        )
        .child(
            view()
                .flex_1()
                .h_full()
                .bg(t::ac(p.bg))
                .p(Space::Sm.to_points())
                .flex_col()
                .gap(Space::Xs.to_points())
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(Metric::InsetCompact.points())
                        .child(
                            view()
                                .w(Metric::WidthThemePreviewTitle.points())
                                .h(Space::Xs.to_points())
                                .rounded(Metric::StrokeFocus.points())
                                .bg(t::ac(p.text)),
                        )
                        .child(
                            view()
                                .w(Metric::WidthIcon.points())
                                .h(Space::Sm.to_points())
                                .rounded_full()
                                .bg(t::ac(p.ok).opacity(0.4)),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(Metric::InsetCompact.points())
                        .child(
                            view()
                                .size(Space::Sm.to_points())
                                .rounded_full()
                                .bg(t::ac(p.ok)),
                        )
                        .child(
                            view()
                                .w(Space::Md.to_points())
                                .h(Metric::InsetTight.points())
                                .bg(t::ac(p.ok)),
                        )
                        .child(
                            view()
                                .size(Space::Sm.to_points())
                                .rounded_full()
                                .bg(t::ac(p.warn)),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .rounded(Metric::CornerSmall.points())
                        .bg(t::ac(p.gate_bg))
                        .border(Metric::StrokeOutline.points())
                        .border_color(t::ac(p.warn).opacity(0.4))
                        .px(Space::Xs.to_points())
                        .py(Metric::InsetCompact.points())
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            view()
                                .size(Space::Xs.to_points())
                                .rounded_full()
                                .bg(t::ac(p.warn)),
                        )
                        .child(
                            view()
                                .w(Space::Xxl.to_points())
                                .h(Metric::InsetRowPlus.points())
                                .rounded(Metric::InsetBadge.points())
                                .bg(t::ac(p.accent)),
                        ),
                ),
        )
}

/// 主题色板元信息列：名称 / 标语 / 描述 / swatch。
pub fn theme_preset_meta(p: &Palette) -> View {
    view()
        .flex_1()
        .flex_col()
        .gap(Space::Xs.to_points())
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(Space::Md.to_points())
                .child(heading(p.name.to_string(), 14.0))
                .child(text_label(p.tagline.to_string(), 11.0, Paint::Hint.color())),
        )
        .child(text_label(
            p.desc.to_string(),
            11.5,
            Paint::Secondary.color(),
        ))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(Metric::InsetDense.points())
                .child(theme_swatch_dot(p.accent))
                .child(theme_swatch_dot(p.accent_soft))
                .child(theme_swatch_dot(p.ok))
                .child(theme_swatch_dot(p.warn))
                .child(theme_swatch_dot(p.bad))
                .child(view().ml(Space::Xs.to_points()).child(mono_label(
                    format!("#{:06X}", p.accent),
                    10.0,
                    Paint::Hint.color(),
                ))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_display_name_falls_back_for_unknown_id() {
        assert_eq!(theme_display_name("nonexistent"), "冰川青蓝");
        let first = theme_presets().first().expect("至少应有一套内置色板");
        assert_eq!(theme_display_name(first.id), first.name);
    }

    #[test]
    fn theme_preview_builders_construct() {
        let p = theme_presets()[0];
        let _ = theme_mini_preview(&p);
        let _ = theme_swatch_dot(p.accent);
        let _ = theme_preset_meta(&p);
    }
}
