use nsh_base::tokens_of;
use nsh_core::prelude::*;

pub const HEX_BG: u32 = 0x0B0F17;
pub const HEX_BG_SIDE: u32 = 0x0E131D;
pub const HEX_CARD: u32 = 0x141B28;
pub const HEX_CARD_ALT: u32 = 0x192233;
pub const HEX_MUTED: u32 = 0x1E293D;
pub const HEX_BORDER: u32 = 0x243047;
pub const HEX_TEXT: u32 = 0xEDF2FC;
pub const HEX_TEXT_SEC: u32 = 0xA8B4CA;
pub const HEX_TEXT_MUTED: u32 = 0x6E7C96;
pub const HEX_ACCENT: u32 = 0x6366F1;
pub const HEX_ACCENT_SOFT: u32 = 0x818CF8;
pub const HEX_CYAN: u32 = 0x22D3EE;
pub const HEX_OK: u32 = 0x34D399;
pub const HEX_WARN: u32 = 0xFBBF24;
pub const HEX_BAD: u32 = 0xFB7185;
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
pub fn border() -> AdaptiveColor {
    ac(HEX_BORDER).opacity(0.72)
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
pub fn accent_soft() -> AdaptiveColor {
    ac(HEX_ACCENT_SOFT)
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
        "accent" => accent(),
        "ok" => ok(),
        "warn" => warn(),
        "bad" => bad(),
        "cyan" => cyan(),
        _ => text_muted(),
    }
}

pub fn tone_bg(tone: &str) -> AdaptiveColor {
    tone_color(tone).opacity(0.13)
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
  "name": "Workbench Obsidian",
  "cssVars": {
    "theme": {
      "radius": "0.75rem",
      "font-sans": "-apple-system, BlinkMacSystemFont, PingFang SC, sans-serif",
      "font-mono": "Menlo, SF Mono, JetBrains Mono, monospace"
    },
    "light": {
      "background": "#0B0F17",
      "foreground": "#EDF2FC",
      "card": "#141B28",
      "card-foreground": "#EDF2FC",
      "popover": "#161E2C",
      "popover-foreground": "#EDF2FC",
      "primary": "#6366F1",
      "primary-foreground": "#FFFFFF",
      "secondary": "#1B2538",
      "secondary-foreground": "#EDF2FC",
      "muted": "#1B2538",
      "muted-foreground": "#8A98B2",
      "accent": "#232F48",
      "accent-foreground": "#EDF2FC",
      "destructive": "#FB7185",
      "border": "#243047",
      "input": "#2A3854",
      "ring": "#818CF8",
      "chart-1": "#6366F1",
      "chart-2": "#22D3EE",
      "chart-3": "#34D399",
      "chart-4": "#FBBF24",
      "chart-5": "#FB7185",
      "sidebar": "#0E131D",
      "sidebar-foreground": "#EDF2FC",
      "sidebar-primary": "#6366F1",
      "sidebar-primary-foreground": "#FFFFFF",
      "sidebar-accent": "#1B2538",
      "sidebar-accent-foreground": "#EDF2FC",
      "sidebar-border": "#1F2A3D",
      "sidebar-ring": "#818CF8",
      "selection": "#3B4A78"
    },
    "dark": {
      "background": "#0B0F17",
      "foreground": "#EDF2FC",
      "card": "#141B28",
      "card-foreground": "#EDF2FC",
      "popover": "#161E2C",
      "popover-foreground": "#EDF2FC",
      "primary": "#6366F1",
      "primary-foreground": "#FFFFFF",
      "secondary": "#1B2538",
      "secondary-foreground": "#EDF2FC",
      "muted": "#1B2538",
      "muted-foreground": "#8A98B2",
      "accent": "#232F48",
      "accent-foreground": "#EDF2FC",
      "destructive": "#FB7185",
      "border": "#243047",
      "input": "#2A3854",
      "ring": "#818CF8",
      "chart-1": "#6366F1",
      "chart-2": "#22D3EE",
      "chart-3": "#34D399",
      "chart-4": "#FBBF24",
      "chart-5": "#FB7185",
      "sidebar": "#0E131D",
      "sidebar-foreground": "#EDF2FC",
      "sidebar-primary": "#6366F1",
      "sidebar-primary-foreground": "#FFFFFF",
      "sidebar-accent": "#1B2538",
      "sidebar-accent-foreground": "#EDF2FC",
      "sidebar-border": "#1F2A3D",
      "sidebar-ring": "#818CF8",
      "selection": "#3B4A78"
    }
  }
}"##;
