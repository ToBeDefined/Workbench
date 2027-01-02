//! 工作流画布 Painter 墨色：把视图侧的 `hsla` / `current` 耦合收进 ui-kit。
use crate::tokens::{self as t, Palette};
use nsh_core::prelude::*;

/// 当前激活色板（画布网格 / 边 / 小地图共用）。
pub fn active_palette() -> Palette {
    t::current()
}

/// 按源节点运行时状态选择边颜色；选中态强制主行动色。
pub fn edge_color(pal: &Palette, from_status: &str, is_selected: bool) -> Hsla {
    if is_selected {
        return t::hsla(pal.accent);
    }
    match from_status {
        "done" => t::hsla_op(pal.ok, 0.78),
        "waiting_gate" => t::hsla_op(pal.warn, 0.85),
        "failed" => t::hsla_op(pal.bad, 0.85),
        _ => t::hsla_op(pal.accent, 0.52),
    }
}

/// 选中边外圈光晕。
pub fn edge_selection_glow(pal: &Palette) -> Hsla {
    t::hsla_op(pal.accent, 0.2)
}

/// 画布点阵网格线。
pub fn grid_line(pal: &Palette) -> Hsla {
    t::hsla_op(pal.border, if pal.is_light { 0.85 } else { 0.9 })
}

/// 纯主行动色描边/填充（连线预览端点等）。
pub fn accent_ink(pal: &Palette) -> Hsla {
    t::hsla(pal.accent)
}

/// 带透明度的主行动色填充（小地图节点等）。
pub fn accent_fill(pal: &Palette, opacity: f32) -> Hsla {
    t::hsla_op(pal.accent, opacity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_color_uses_status_and_selection() {
        let pal = active_palette();
        let selected = edge_color(&pal, "done", true);
        assert_eq!(selected, accent_ink(&pal));
        let done = edge_color(&pal, "done", false);
        assert_eq!(done, t::hsla_op(pal.ok, 0.78));
        let waiting = edge_color(&pal, "waiting_gate", false);
        assert_eq!(waiting, t::hsla_op(pal.warn, 0.85));
        let failed = edge_color(&pal, "failed", false);
        assert_eq!(failed, t::hsla_op(pal.bad, 0.85));
        let idle = edge_color(&pal, "", false);
        assert_eq!(idle, t::hsla_op(pal.accent, 0.52));
    }

    #[test]
    fn grid_and_fill_helpers_are_stable() {
        let pal = active_palette();
        assert_eq!(edge_selection_glow(&pal), t::hsla_op(pal.accent, 0.2));
        assert_eq!(accent_fill(&pal, 0.55), t::hsla_op(pal.accent, 0.55));
        let _ = grid_line(&pal);
    }
}
