use nsh_base::tokens_of;
use nsh_core::prelude::*;

// Graphite & Ember (墨岩与琥珀) — warm graphite neutrals, ember amber primary action,
// jade reserved for independent verification pass, coral for failures / destructive risk.
pub const HEX_BG: u32 = 0x131210;
pub const HEX_BG_SIDE: u32 = 0x191815;
pub const HEX_CARD: u32 = 0x1D1C19;
pub const HEX_CARD_ALT: u32 = 0x24221E;
pub const HEX_MUTED: u32 = 0x28251F;
pub const HEX_BORDER: u32 = 0x322E28;
pub const HEX_WELL: u32 = 0x0F0E0C;
pub const HEX_TEXT: u32 = 0xF2EFE9;
pub const HEX_TEXT_SEC: u32 = 0xB7B1A6;
pub const HEX_TEXT_MUTED: u32 = 0x8C8579;

pub const HEX_ACCENT: u32 = 0xF2A33B;
pub const HEX_ACCENT_HOVER: u32 = 0xF8B557;
pub const HEX_ACCENT_SOFT: u32 = 0xF6BD68;
pub const HEX_ACCENT_INK: u32 = 0x1B1307;
pub const HEX_STONE: u32 = 0xA99B85;

pub const HEX_CYAN: u32 = 0x5AB0E8;
pub const HEX_OK: u32 = 0x3CC98A;
pub const HEX_WARN: u32 = 0xF2B44A;
pub const HEX_BAD: u32 = 0xEF6461;
pub const HEX_WHITE: u32 = 0xFFFFFF;
pub const HEX_BLACK: u32 = 0x000000;

pub fn ac(hex: u32) -> AdaptiveColor {
    AdaptiveColor::rgb(hex, hex)
}

pub fn hsla(hex: u32) -> Hsla {
    rgb(hex).to_hsla()
}

pub fn hsla_op(hex: u32, opacity: f32) -> Hsla {
    rgb(hex).to_hsla().opacity(opacity)
}

pub fn ac_op(hex: u32, opacity: f32) -> AdaptiveColor {
    ac(hex).opacity(opacity)
}

pub fn bg() -> AdaptiveColor {
    ac(HEX_BG)
}
pub fn bg_side() -> AdaptiveColor {
    ac(HEX_BG_SIDE)
}
pub fn card() -> AdaptiveColor {
    ac(HEX_CARD)
}
pub fn card_alt() -> AdaptiveColor {
    ac(HEX_CARD_ALT)
}
pub fn muted() -> AdaptiveColor {
    ac(HEX_MUTED)
}
pub fn well() -> AdaptiveColor {
    ac(HEX_WELL)
}
pub fn border() -> AdaptiveColor {
    ac(HEX_BORDER).opacity(0.78)
}
pub fn hairline() -> AdaptiveColor {
    ac(0xFFFFFF).opacity(0.055)
}
pub fn text() -> AdaptiveColor {
    ac(HEX_TEXT)
}
pub fn text_sec() -> AdaptiveColor {
    ac(HEX_TEXT_SEC)
}
pub fn text_muted() -> AdaptiveColor {
    ac(HEX_TEXT_MUTED)
}
pub fn accent() -> AdaptiveColor {
    ac(HEX_ACCENT)
}
pub fn accent_hover() -> AdaptiveColor {
    ac(HEX_ACCENT_HOVER)
}
pub fn accent_soft() -> AdaptiveColor {
    ac(HEX_ACCENT_SOFT)
}
pub fn accent_ink() -> AdaptiveColor {
    ac(HEX_ACCENT_INK)
}
pub fn accent_tint(opacity: f32) -> AdaptiveColor {
    ac(HEX_ACCENT).opacity(opacity)
}
pub fn cyan() -> AdaptiveColor {
    ac(HEX_CYAN)
}
pub fn ok() -> AdaptiveColor {
    ac(HEX_OK)
}
pub fn warn() -> AdaptiveColor {
    ac(HEX_WARN)
}
pub fn bad() -> AdaptiveColor {
    ac(HEX_BAD)
}

pub fn tone_color(tone: &str) -> AdaptiveColor {
    match tone {
        "accent" => accent_soft(),
        "ok" => ac(0x4AD897),
        "warn" => warn(),
        "bad" => ac(0xF57B78),
        "cyan" => cyan(),
        _ => text_muted(),
    }
}

pub fn tone_bg(tone: &str) -> AdaptiveColor {
    match tone {
        "accent" => accent().opacity(0.13),
        "ok" => ok().opacity(0.12),
        "warn" => warn().opacity(0.12),
        "bad" => bad().opacity(0.12),
        "cyan" => cyan().opacity(0.12),
        _ => ac(0xFFFFFF).opacity(0.05),
    }
}

pub fn magpie_bezier() -> Easing {
    Easing::Bezier(0.23, 1.0, 0.32, 1.0)
}

pub fn spring_snappy() -> Spring {
    Spring::from_stiffness(340.0).damping_ratio(0.86)
}

pub fn spring_bouncy() -> Spring {
    Spring::from_stiffness(420.0).damping_ratio(0.72)
}

pub fn apply_dark_theme() {
    set_color_scheme(Appearance::Dark);
    if let Ok(tokens) = tokens_of(Some(THEME_JSON)) {
        set_tokens(tokens);
    }
}

pub const THEME_JSON: &str = r##"{
  "name": "Workbench Graphite Ember",
  "cssVars": {
    "theme": {
      "radius": "0.625rem",
      "font-sans": "-apple-system, BlinkMacSystemFont, PingFang SC, sans-serif",
      "font-mono": "SF Mono, Menlo, JetBrains Mono, monospace"
    },
    "light": {
      "background": "#131210",
      "foreground": "#F2EFE9",
      "card": "#1D1C19",
      "card-foreground": "#F2EFE9",
      "popover": "#1D1C19",
      "popover-foreground": "#F2EFE9",
      "primary": "#F2A33B",
      "primary-foreground": "#1B1307",
      "secondary": "#262420",
      "secondary-foreground": "#F2EFE9",
      "muted": "#24221E",
      "muted-foreground": "#8C8579",
      "accent": "#2C2822",
      "accent-foreground": "#F6BD68",
      "destructive": "#EF6461",
      "border": "#322E28",
      "input": "#3B362E",
      "ring": "#F6BD68",
      "chart-1": "#F2A33B",
      "chart-2": "#3CC98A",
      "chart-3": "#5AB0E8",
      "chart-4": "#F2B44A",
      "chart-5": "#EF6461",
      "sidebar": "#191815",
      "sidebar-foreground": "#F2EFE9",
      "sidebar-primary": "#F2A33B",
      "sidebar-primary-foreground": "#1B1307",
      "sidebar-accent": "#262420",
      "sidebar-accent-foreground": "#F2EFE9",
      "sidebar-border": "#2B2823",
      "sidebar-ring": "#F6BD68",
      "selection": "#4A3820"
    },
    "dark": {
      "background": "#131210",
      "foreground": "#F2EFE9",
      "card": "#1D1C19",
      "card-foreground": "#F2EFE9",
      "popover": "#1D1C19",
      "popover-foreground": "#F2EFE9",
      "primary": "#F2A33B",
      "primary-foreground": "#1B1307",
      "secondary": "#262420",
      "secondary-foreground": "#F2EFE9",
      "muted": "#24221E",
      "muted-foreground": "#8C8579",
      "accent": "#2C2822",
      "accent-foreground": "#F6BD68",
      "destructive": "#EF6461",
      "border": "#322E28",
      "input": "#3B362E",
      "ring": "#F6BD68",
      "chart-1": "#F2A33B",
      "chart-2": "#3CC98A",
      "chart-3": "#5AB0E8",
      "chart-4": "#F2B44A",
      "chart-5": "#EF6461",
      "sidebar": "#191815",
      "sidebar-foreground": "#F2EFE9",
      "sidebar-primary": "#F2A33B",
      "sidebar-primary-foreground": "#1B1307",
      "sidebar-accent": "#262420",
      "sidebar-accent-foreground": "#F2EFE9",
      "sidebar-border": "#2B2823",
      "sidebar-ring": "#F6BD68",
      "selection": "#4A3820"
    }
  }
}"##;
