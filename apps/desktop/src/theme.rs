use nsh_base::tokens_of;
use nsh_core::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};

// Theme color system ("Design Color" v3):
// Accent is the brand / primary-action color; gate & warning stay amber across ALL themes
// so "amber = human decision required" never collides with primary buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub id: &'static str,
    pub name: &'static str,
    pub tagline: &'static str,
    pub desc: &'static str,
    pub bg: u32,
    pub bg_side: u32,
    pub card: u32,
    pub card_alt: u32,
    pub well: u32,
    pub muted: u32,
    pub border: u32,
    pub track_bg: u32,
    pub seg_active: u32,
    pub chip_bg: u32,
    pub sub_card: u32,
    pub btn_sec: u32,
    pub btn_sec_hover: u32,
    pub modal_bg: u32,
    pub modal_border: u32,
    pub text: u32,
    pub text_sec: u32,
    pub text_muted: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub accent_soft: u32,
    pub accent_ink: u32,
    pub driver: u32,
    pub ok: u32,
    pub ok_soft: u32,
    pub warn: u32,
    pub bad: u32,
    pub bad_soft: u32,
    pub cyan: u32,
    pub is_light: bool,
    pub gate_bg: u32,
    pub code_fg: u32,
}

pub const PALETTE_GLACIER: Palette = Palette {
    id: "glacier",
    name: "冰川青蓝",
    tagline: "默认 · 冷岩青灰 + 冰川蓝主色",
    desc: "冰川蓝负责主行动，琥珀金只负责门禁拍板；清爽通透、零语义撞车。",
    bg: 0x10151C,
    bg_side: 0x161D27,
    card: 0x1C2530,
    card_alt: 0x253140,
    well: 0x0B1017,
    muted: 0x222D3B,
    border: 0x2E3B4C,
    track_bg: 0x0E141C,
    seg_active: 0x17384E,
    chip_bg: 0x1E2C3B,
    sub_card: 0x17202B,
    btn_sec: 0x232F3D,
    btn_sec_hover: 0x2E3C4D,
    modal_bg: 0x18212C,
    modal_border: 0x364557,
    text: 0xEDF3FA,
    text_sec: 0xB0BECD,
    text_muted: 0x8696A8,
    accent: 0x38BDF8,
    accent_hover: 0x5CCBFC,
    accent_soft: 0x6DD4FF,
    accent_ink: 0x06202E,
    driver: 0xD8B273,
    ok: 0x34D399,
    ok_soft: 0x4FE0AB,
    warn: 0xF2B44A,
    bad: 0xF26D6D,
    bad_soft: 0xFA8585,
    cyan: 0x7DD3FC,
    is_light: false,
    gate_bg: 0x211D14,
    code_fg: 0xEAE0CE,
};

pub const PALETTE_MONOCHROME: Palette = Palette {
    id: "monochrome",
    name: "曜石月白",
    tagline: "极简黑白灰 · 月白主按钮",
    desc: "纯中性深灰底配月白实心按钮，颜色只在语义状态处出现，极简克制。",
    bg: 0x131416,
    bg_side: 0x191A1D,
    card: 0x202125,
    card_alt: 0x282A2F,
    well: 0x0D0E10,
    muted: 0x26282E,
    border: 0x32353C,
    track_bg: 0x0F1013,
    seg_active: 0x2C2F37,
    chip_bg: 0x26282E,
    sub_card: 0x1A1B1F,
    btn_sec: 0x282A30,
    btn_sec_hover: 0x34373F,
    modal_bg: 0x1C1D22,
    modal_border: 0x3C3F48,
    text: 0xF3F5F8,
    text_sec: 0xB7BBC4,
    text_muted: 0x8E939F,
    accent: 0xF0F4FA,
    accent_hover: 0xFFFFFF,
    accent_soft: 0xFFFFFF,
    accent_ink: 0x111317,
    driver: 0xB8C4D6,
    ok: 0x34D399,
    ok_soft: 0x4AD897,
    warn: 0xF2B44A,
    bad: 0xEF6461,
    bad_soft: 0xF57B78,
    cyan: 0x7CC4FA,
    is_light: false,
    gate_bg: 0x211D14,
    code_fg: 0xEAE0CE,
};

pub const PALETTE_COPPER: Palette = Palette {
    id: "copper",
    name: "熔岩暖铜",
    tagline: "暖色进阶 · 赤铜橘主色",
    desc: "赤铜橘（偏橘而非黄琥珀）替代旧版琥珀主色，保留温度但不再与门禁撞色。",
    bg: 0x141312,
    bg_side: 0x1A1817,
    card: 0x211E1C,
    card_alt: 0x2A2623,
    well: 0x0D0C0B,
    muted: 0x2A2521,
    border: 0x353029,
    track_bg: 0x100F0E,
    seg_active: 0x352720,
    chip_bg: 0x2A2521,
    sub_card: 0x1B1917,
    btn_sec: 0x2A2521,
    btn_sec_hover: 0x37302A,
    modal_bg: 0x1E1B19,
    modal_border: 0x423A32,
    text: 0xF5F1EB,
    text_sec: 0xC0B8AE,
    text_muted: 0x968D81,
    accent: 0xEE734A,
    accent_hover: 0xFB8660,
    accent_soft: 0xFFA07E,
    accent_ink: 0x221007,
    driver: 0xD8B273,
    ok: 0x3CC98A,
    ok_soft: 0x4AD897,
    warn: 0xF2B44A,
    bad: 0xEF5350,
    bad_soft: 0xFF7A76,
    cyan: 0x5AB0E8,
    is_light: false,
    gate_bg: 0x211D14,
    code_fg: 0xEAE0CE,
};

pub const PALETTE_VIOLET: Palette = Palette {
    id: "violet",
    name: "星云紫晶",
    tagline: "通透薰衣草紫 · 深紫岩底",
    desc: "更明亮通透的紫晶色，告别旧版深靛蓝的沉闷感，适合喜欢冷紫的用户。",
    bg: 0x13131A,
    bg_side: 0x191922,
    card: 0x20202C,
    card_alt: 0x292938,
    well: 0x0C0C12,
    muted: 0x262538,
    border: 0x333246,
    track_bg: 0x0E0E15,
    seg_active: 0x2D2849,
    chip_bg: 0x262438,
    sub_card: 0x1B1B26,
    btn_sec: 0x262535,
    btn_sec_hover: 0x323047,
    modal_bg: 0x1C1B28,
    modal_border: 0x3E3B58,
    text: 0xF2F2FA,
    text_sec: 0xBDBDD4,
    text_muted: 0x9292AE,
    accent: 0x9B8AFB,
    accent_hover: 0xB0A2FF,
    accent_soft: 0xC4B8FF,
    accent_ink: 0x1A1238,
    driver: 0x9CC8F5,
    ok: 0x34D399,
    ok_soft: 0x4AD897,
    warn: 0xF2B44A,
    bad: 0xF26D6D,
    bad_soft: 0xFA8585,
    cyan: 0x5AB0E8,
    is_light: false,
    gate_bg: 0x211D14,
    code_fg: 0xEAE0CE,
};

pub const PALETTE_PORCELAIN: Palette = Palette {
    id: "porcelain",
    name: "瓷白冰川蓝",
    tagline: "白肤 · 冷瓷白 + 冰川蓝白字按钮",
    desc: "柔和冷瓷白画布托纯白卡片，冰川蓝主按钮配白字；清爽明亮，最适合白天办公与代码审阅。",
    bg: 0xF5F8FC,
    bg_side: 0xECF1F8,
    card: 0xFFFFFF,
    card_alt: 0xE8EFF8,
    well: 0xF1F5FA,
    muted: 0xE6EEF8,
    border: 0xD4DFEE,
    track_bg: 0xE7EEF7,
    seg_active: 0xDCEBFD,
    chip_bg: 0xE4EFFC,
    sub_card: 0xFFFFFF,
    btn_sec: 0xEAEFF7,
    btn_sec_hover: 0xDEE7F3,
    modal_bg: 0xFFFFFF,
    modal_border: 0xCFDCEC,
    text: 0x162235,
    text_sec: 0x43536A,
    text_muted: 0x5E6E85,
    accent: 0x1C74D4,
    accent_hover: 0x1663B8,
    accent_soft: 0x125EC2,
    accent_ink: 0xFFFFFF,
    driver: 0x8A5B12,
    ok: 0x12805C,
    ok_soft: 0x0D6E4E,
    warn: 0x9C5B00,
    bad: 0xD9383A,
    bad_soft: 0xC42528,
    cyan: 0x0E7490,
    is_light: true,
    gate_bg: 0xFFF7E4,
    code_fg: 0x334155,
};

pub const PALETTE_IVORY: Palette = Palette {
    id: "ivory",
    name: "暖玉青碧",
    tagline: "白肤 · 纸感暖白 + 翡翠青碧",
    desc: "温润米纸白配青碧色主按钮（白字），像高级纸品手账一样温润不刺眼，适合长时阅读。",
    bg: 0xF8F5EF,
    bg_side: 0xF0ECE4,
    card: 0xFFFFFF,
    card_alt: 0xEFEAE0,
    well: 0xF3EFE7,
    muted: 0xEFE9DE,
    border: 0xDED6C7,
    track_bg: 0xECE6DC,
    seg_active: 0xD3ECE6,
    chip_bg: 0xE5F2EE,
    sub_card: 0xFFFFFF,
    btn_sec: 0xEFECE5,
    btn_sec_hover: 0xE4DFD4,
    modal_bg: 0xFFFFFF,
    modal_border: 0xD8CFC0,
    text: 0x25211B,
    text_sec: 0x564F44,
    text_muted: 0x746A5C,
    accent: 0x0E7C6B,
    accent_hover: 0x0B6657,
    accent_soft: 0x0A6B5B,
    accent_ink: 0xFFFFFF,
    driver: 0x8C5A17,
    ok: 0x127A56,
    ok_soft: 0x0C6947,
    warn: 0x9C5B00,
    bad: 0xD43636,
    bad_soft: 0xBC2626,
    cyan: 0x0E7490,
    is_light: true,
    gate_bg: 0xFFF6DF,
    code_fg: 0x3E382E,
};

pub const PALETTE_FROST: Palette = Palette {
    id: "frost",
    name: "霜白曜石",
    tagline: "白肤 · 霜白底 + 炭黑主按钮",
    desc: "黑白极简浅色版（与暗肤「曜石月白」互为镜像），炭黑主按钮配纯白字，利落专业。",
    bg: 0xF7F8FA,
    bg_side: 0xEFF1F5,
    card: 0xFFFFFF,
    card_alt: 0xECEFF4,
    well: 0xF2F4F8,
    muted: 0xE7EBF2,
    border: 0xD8DEE8,
    track_bg: 0xE8ECF2,
    seg_active: 0xE3E7EE,
    chip_bg: 0xE8ECF2,
    sub_card: 0xFFFFFF,
    btn_sec: 0xECF0F5,
    btn_sec_hover: 0xE1E7EF,
    modal_bg: 0xFFFFFF,
    modal_border: 0xD4DCE8,
    text: 0x14181F,
    text_sec: 0x444D5C,
    text_muted: 0x627080,
    accent: 0x1D222B,
    accent_hover: 0x333B49,
    accent_soft: 0x1D222B,
    accent_ink: 0xFFFFFF,
    driver: 0x6E5B3A,
    ok: 0x12805C,
    ok_soft: 0x0E704F,
    warn: 0x9C5B00,
    bad: 0xD43838,
    bad_soft: 0xC02626,
    cyan: 0x0E7490,
    is_light: true,
    gate_bg: 0xFFF7E4,
    code_fg: 0x333E4D,
};

pub const DEFAULT_PALETTE_ID: &str = "glacier";
pub const PALETTES: [Palette; 7] = [
    PALETTE_PORCELAIN,
    PALETTE_IVORY,
    PALETTE_FROST,
    PALETTE_GLACIER,
    PALETTE_MONOCHROME,
    PALETTE_COPPER,
    PALETTE_VIOLET,
];

const DEFAULT_IDX: usize = 3;
static ACTIVE_IDX: AtomicUsize = AtomicUsize::new(DEFAULT_IDX);

pub fn palettes() -> &'static [Palette] {
    &PALETTES
}

pub fn current() -> Palette {
    let idx = ACTIVE_IDX.load(Ordering::Relaxed);
    PALETTES[idx.min(PALETTES.len() - 1)]
}

pub fn active_id() -> &'static str {
    current().id
}

pub fn palette_by_id(id: &str) -> Option<&'static Palette> {
    PALETTES.iter().find(|p| p.id == id)
}

pub fn set_active_by_id(id: &str) -> bool {
    let Some((idx, _)) = PALETTES.iter().enumerate().find(|(_, p)| p.id == id) else {
        return false;
    };
    ACTIVE_IDX.store(idx, Ordering::Relaxed);
    apply_active_theme();
    let _ = persist_theme_id(id);
    true
}

fn storage_file() -> Option<std::path::PathBuf> {
    if let Ok(p) = std::env::var("WB_THEME_FILE") {
        if !p.is_empty() {
            return Some(std::path::PathBuf::from(p));
        }
    }
    std::env::var("HOME")
        .ok()
        .map(|h| std::path::PathBuf::from(h).join(".workbench/desktop-theme"))
}

fn persist_theme_id(id: &str) -> std::io::Result<()> {
    if let Some(path) = storage_file() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, id)?;
    }
    Ok(())
}

pub fn init_from_storage() {
    if let Some(path) = storage_file() {
        if let Ok(saved) = std::fs::read_to_string(path) {
            let trimmed = saved.trim();
            if let Some((idx, _)) = PALETTES.iter().enumerate().find(|(_, p)| p.id == trimmed) {
                ACTIVE_IDX.store(idx, Ordering::Relaxed);
            }
        }
    }
}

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
    ac(current().bg)
}
pub fn bg_side() -> AdaptiveColor {
    ac(current().bg_side)
}
pub fn card() -> AdaptiveColor {
    ac(current().card)
}
pub fn card_alt() -> AdaptiveColor {
    ac(current().card_alt)
}
pub fn muted() -> AdaptiveColor {
    ac(current().muted)
}
pub fn well() -> AdaptiveColor {
    ac(current().well)
}
pub fn border() -> AdaptiveColor {
    if current().is_light {
        ac(current().border)
    } else {
        ac(current().border).opacity(0.82)
    }
}
pub fn hairline() -> AdaptiveColor {
    if current().is_light {
        ac(current().border).opacity(0.85)
    } else {
        ac(current().border).opacity(0.55)
    }
}
pub fn track_bg() -> AdaptiveColor {
    ac(current().track_bg)
}
pub fn seg_active() -> AdaptiveColor {
    ac(current().seg_active)
}
pub fn chip_bg() -> AdaptiveColor {
    ac(current().chip_bg)
}
pub fn sub_card() -> AdaptiveColor {
    ac(current().sub_card)
}
pub fn btn_sec() -> AdaptiveColor {
    ac(current().btn_sec)
}
pub fn btn_sec_hover() -> AdaptiveColor {
    ac(current().btn_sec_hover)
}
pub fn modal_bg() -> AdaptiveColor {
    ac(current().modal_bg)
}
pub fn modal_border() -> AdaptiveColor {
    ac(current().modal_border)
}
pub fn text() -> AdaptiveColor {
    ac(current().text)
}
pub fn text_sec() -> AdaptiveColor {
    ac(current().text_sec)
}
pub fn text_muted() -> AdaptiveColor {
    ac(current().text_muted)
}
pub fn accent() -> AdaptiveColor {
    ac(current().accent)
}
pub fn accent_hover() -> AdaptiveColor {
    ac(current().accent_hover)
}
pub fn accent_soft() -> AdaptiveColor {
    ac(current().accent_soft)
}
pub fn accent_ink() -> AdaptiveColor {
    ac(current().accent_ink)
}
pub fn hover_tint(opacity: f32) -> AdaptiveColor {
    if current().is_light {
        ac(0x162235).opacity(opacity)
    } else {
        ac(0xFFFFFF).opacity(opacity)
    }
}
pub fn accent_tint(opacity: f32) -> AdaptiveColor {
    ac(current().accent).opacity(opacity)
}
pub fn primary_border() -> AdaptiveColor {
    ac(current().accent_soft).opacity(0.48)
}
pub fn driver_color() -> AdaptiveColor {
    ac(current().driver)
}
pub fn cyan() -> AdaptiveColor {
    ac(current().cyan)
}
pub fn ok() -> AdaptiveColor {
    ac(current().ok)
}
pub fn warn() -> AdaptiveColor {
    ac(current().warn)
}
pub fn bad() -> AdaptiveColor {
    ac(current().bad)
}
pub fn gate_card_bg() -> AdaptiveColor {
    ac(current().gate_bg)
}
pub const FOCUS_RING: u32 = 0x818CF8;

pub fn focus_ring() -> AdaptiveColor {
    ac(FOCUS_RING)
}
pub fn code_fg() -> AdaptiveColor {
    ac(current().code_fg)
}

pub fn tone_color(tone: &str) -> AdaptiveColor {
    let p = current();
    match tone {
        "accent" => ac(p.accent_soft),
        "ok" => ac(p.ok_soft),
        "warn" => ac(p.warn),
        "bad" => ac(p.bad_soft),
        "cyan" => ac(p.cyan),
        _ => ac(p.text_muted),
    }
}

pub fn tone_bg(tone: &str) -> AdaptiveColor {
    let p = current();
    match tone {
        "accent" => ac(p.accent).opacity(0.13),
        "ok" => ac(p.ok).opacity(0.12),
        "warn" => ac(p.warn).opacity(0.12),
        "bad" => ac(p.bad).opacity(0.12),
        "cyan" => ac(p.cyan).opacity(0.12),
        _ => hover_tint(0.06),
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

fn hx(v: u32) -> String {
    format!("#{v:06X}")
}

pub fn theme_json() -> String {
    let p = current();
    let dark = serde_json::json!({
        "background": hx(p.bg),
        "foreground": hx(p.text),
        "card": hx(p.card),
        "card-foreground": hx(p.text),
        "popover": hx(p.modal_bg),
        "popover-foreground": hx(p.text),
        "primary": hx(p.accent),
        "primary-foreground": hx(p.accent_ink),
        "secondary": hx(p.btn_sec),
        "secondary-foreground": hx(p.text),
        "muted": hx(p.muted),
        "muted-foreground": hx(p.text_muted),
        "accent": hx(p.btn_sec),
        "accent-foreground": hx(p.text),
        "destructive": hx(p.bad),
        "border": hx(p.border),
        "input": hx(p.border),
        "ring": hx(p.accent),
        "chart-1": hx(p.accent),
        "chart-2": hx(p.ok),
        "chart-3": hx(p.cyan),
        "chart-4": hx(p.warn),
        "chart-5": hx(p.bad),
        "sidebar": hx(p.bg_side),
        "sidebar-foreground": hx(p.text),
        "sidebar-primary": hx(p.accent),
        "sidebar-primary-foreground": hx(p.accent_ink),
        "sidebar-accent": hx(p.btn_sec),
        "sidebar-accent-foreground": hx(p.text),
        "sidebar-border": hx(p.border),
        "sidebar-ring": hx(p.accent),
        "selection": hx(p.seg_active)
    });
    serde_json::json!({
        "name": format!("Workbench {}", p.name),
        "cssVars": {
            "theme": {
                "radius": "0.625rem",
                "font-sans": "-apple-system, BlinkMacSystemFont, PingFang SC, sans-serif",
                "font-mono": "SF Mono, Menlo, JetBrains Mono, monospace"
            },
            "light": dark,
            "dark": dark
        }
    })
    .to_string()
}

pub fn apply_palette_tokens() {
    let j = theme_json();
    if let Ok(tokens) = tokens_of(Some(&j)) {
        set_tokens(tokens);
    }
}

pub fn apply_active_theme() {
    let p = current();
    set_color_scheme(if p.is_light {
        Appearance::Light
    } else {
        Appearance::Dark
    });
    apply_palette_tokens();
}

#[cfg(test)]
mod palette_tests {
    use super::*;

    fn srgb_lin(ch: u8) -> f32 {
        let c = ch as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn lum(hex: u32) -> f32 {
        let r = srgb_lin(((hex >> 16) & 0xFF) as u8);
        let g = srgb_lin(((hex >> 8) & 0xFF) as u8);
        let b = srgb_lin((hex & 0xFF) as u8);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn contrast(a: u32, b: u32) -> f32 {
        let la = lum(a);
        let lb = lum(b);
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn all_four_palettes_meet_wcag_contrast_and_zero_gate_color_collision() {
        assert_eq!(PALETTES.len(), 7);
        assert_eq!(DEFAULT_PALETTE_ID, "glacier");
        assert_eq!(PALETTES[DEFAULT_IDX].id, DEFAULT_PALETTE_ID);
        for (i, p) in PALETTES.iter().enumerate() {
            for q in &PALETTES[i + 1..] {
                assert_ne!(p.id, q.id, "palette ids must be unique");
            }
            assert_ne!(
                p.accent, p.warn,
                "{}: primary accent must not equal gate warning color",
                p.id
            );
            assert_ne!(
                p.accent, p.ok,
                "{}: primary accent must not equal pass green",
                p.id
            );
            assert!(
                contrast(p.accent, p.accent_ink) >= 4.5,
                "{}: primary button ink contrast {:.2} < 4.5",
                p.id,
                contrast(p.accent, p.accent_ink)
            );
            assert!(
                contrast(p.text, p.bg) >= 7.0,
                "{}: main text contrast {:.2} < 7.0",
                p.id,
                contrast(p.text, p.bg)
            );
            assert!(
                contrast(p.text_muted, p.bg) >= 4.5,
                "{}: muted text contrast {:.2} < 4.5",
                p.id,
                contrast(p.text_muted, p.bg)
            );
            assert!(
                contrast(p.accent_soft, p.bg) >= 4.5,
                "{}: accent-soft text contrast {:.2} < 4.5",
                p.id,
                contrast(p.accent_soft, p.bg)
            );
            assert!(
                contrast(p.ok_soft, p.card) >= 4.5,
                "{}: ok-soft text contrast {:.2} < 4.5 on card",
                p.id,
                contrast(p.ok_soft, p.card)
            );
            let j = theme_json();
            assert!(serde_json::from_str::<serde_json::Value>(&j).is_ok());
        }
    }

    #[test]
    fn light_skins_have_bright_surfaces_and_dark_text_and_dark_skins_stay_dark() {
        let lights: Vec<&Palette> = PALETTES.iter().filter(|p| p.is_light).collect();
        let darks: Vec<&Palette> = PALETTES.iter().filter(|p| !p.is_light).collect();
        assert_eq!(lights.len(), 3, "three white-skin presets");
        assert_eq!(darks.len(), 4, "four dark-skin presets");
        assert!(lights.iter().any(|p| p.id == "porcelain"));
        assert!(lights.iter().any(|p| p.id == "ivory"));
        assert!(lights.iter().any(|p| p.id == "frost"));
        for p in lights {
            assert!(lum(p.bg) > 0.80, "{} canvas not light enough", p.id);
            assert!(lum(p.card) > 0.92, "{} card should be near white", p.id);
            assert!(lum(p.text) < 0.05, "{} primary text should be dark", p.id);
        }
        for p in darks {
            assert!(lum(p.bg) < 0.03, "{} canvas not dark enough", p.id);
            assert!(lum(p.text) > 0.80, "{} primary text should be light", p.id);
        }
    }
}
