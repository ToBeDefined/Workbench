pub mod generated;

pub use generated::*;

use nsh_base::tokens_of;
use nsh_core::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};

// Theme color system ("Design Color" v3):
// Accent is the brand / primary-action color; gate & warning stay amber across ALL themes
// so "amber = human decision required" never collides with primary buttons.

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

pub fn select_by_id(id: &str) -> bool {
    let Some((idx, _)) = PALETTES.iter().enumerate().find(|(_, p)| p.id == id) else {
        return false;
    };
    ACTIVE_IDX.store(idx, Ordering::Relaxed);
    true
}

pub fn set_active_by_id(id: &str) -> bool {
    if !select_by_id(id) {
        return false;
    }
    apply_active_theme();
    true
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
    ac(current().border)
}
pub fn hairline() -> AdaptiveColor {
    if current().is_light {
        ac(current().border).opacity(0.85)
    } else {
        ac(current().border).opacity(0.32)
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
pub fn focus_ring() -> AdaptiveColor {
    ac(current().focus_ring)
}
pub fn code_fg() -> AdaptiveColor {
    ac(current().code_fg)
}
pub fn modal_scrim() -> AdaptiveColor {
    if current().is_light {
        ac(0x0F172A).opacity(0.45)
    } else {
        ac(0x000000).opacity(0.62)
    }
}
pub fn selected_row_bg() -> AdaptiveColor {
    seg_active()
}
pub fn selected_row_border() -> AdaptiveColor {
    ac(current().accent).opacity(0.32)
}
pub fn hover_row_bg() -> AdaptiveColor {
    hover_tint(0.04)
}
pub fn warn_banner_bg() -> AdaptiveColor {
    warn().opacity(0.10)
}
pub fn warn_banner_border() -> AdaptiveColor {
    warn().opacity(0.32)
}

pub fn tone_color(tone: &str) -> AdaptiveColor {
    let p = current();
    match tone {
        "accent" => ac(p.accent_soft),
        "ok" => ac(p.ok_soft),
        "warn" => ac(p.warn),
        "bad" => ac(p.bad_soft),
        "cyan" | "info" => ac(p.cyan),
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
        "cyan" | "info" => ac(p.cyan).opacity(0.12),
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
    theme_json_for(current())
}

fn theme_json_for(p: Palette) -> String {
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
        "name": format!("Workstation {}", p.name),
        "cssVars": {
            "theme": {
                "radius": "0.625rem",
                "font-sans": typography::FONT_SANS,
                "font-mono": typography::FONT_MONO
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

    fn hex_to_rgb(hex: u32) -> (f32, f32, f32) {
        (
            ((hex >> 16) & 0xFF) as f32,
            ((hex >> 8) & 0xFF) as f32,
            (hex & 0xFF) as f32,
        )
    }

    fn srgb_lin_f32(ch: f32) -> f32 {
        let c = ch / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn lum_rgb((r, g, b): (f32, f32, f32)) -> f32 {
        0.2126 * srgb_lin_f32(r) + 0.7152 * srgb_lin_f32(g) + 0.0722 * srgb_lin_f32(b)
    }

    fn composite_over(fg: u32, alpha: f32, bg: u32) -> (f32, f32, f32) {
        let (fr, fg_c, fb) = hex_to_rgb(fg);
        let (br, bg_c, bb) = hex_to_rgb(bg);
        let inv = 1.0 - alpha;
        (
            fr * alpha + br * inv,
            fg_c * alpha + bg_c * inv,
            fb * alpha + bb * inv,
        )
    }

    fn contrast_rgb(a: (f32, f32, f32), b: (f32, f32, f32)) -> f32 {
        let la = lum_rgb(a);
        let lb = lum_rgb(b);
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn all_palettes_meet_wcag_aa_text_pills_buttons_and_ui_boundaries() {
        assert_eq!(PALETTES.len(), 7);

        for p in &PALETTES {
            // 1. Preserve visual text hierarchy per mode
            if p.is_light {
                assert!(
                    lum(p.text) < lum(p.text_sec) && lum(p.text_sec) < lum(p.text_muted),
                    "{}: light text luminance hierarchy broken ({:.3}, {:.3}, {:.3})",
                    p.id,
                    lum(p.text),
                    lum(p.text_sec),
                    lum(p.text_muted)
                );
            } else {
                assert!(
                    lum(p.text) > lum(p.text_sec) && lum(p.text_sec) > lum(p.text_muted),
                    "{}: dark text luminance hierarchy broken ({:.3}, {:.3}, {:.3})",
                    p.id,
                    lum(p.text),
                    lum(p.text_sec),
                    lum(p.text_muted)
                );
            }

            // 2. WCAG 2.2 SC 1.4.3 (>= 4.5:1): muted text & placeholders across all surfaces
            let text_surfaces = [
                ("bg", p.bg),
                ("bg_side", p.bg_side),
                ("card", p.card),
                ("card_alt", p.card_alt),
                ("well", p.well),
                ("muted", p.muted),
                ("sub_card", p.sub_card),
                ("modal_bg", p.modal_bg),
                ("track_bg", p.track_bg),
            ];
            for (sname, surface) in text_surfaces {
                let c = contrast(p.text_muted, surface);
                assert!(
                    c >= 4.5,
                    "{}: text_muted on {} contrast {:.2} < 4.5",
                    p.id,
                    sname,
                    c
                );
            }

            // Secondary text across primary surfaces & secondary buttons
            for (sname, surface) in [
                ("bg", p.bg),
                ("bg_side", p.bg_side),
                ("card", p.card),
                ("card_alt", p.card_alt),
                ("btn_sec", p.btn_sec),
            ] {
                let c = contrast(p.text_sec, surface);
                assert!(
                    c >= 4.5,
                    "{}: text_sec on {} contrast {:.2} < 4.5",
                    p.id,
                    sname,
                    c
                );
            }

            // Primary button resting & hover states
            for (state, bg) in [("accent", p.accent), ("accent_hover", p.accent_hover)] {
                let c = contrast(p.accent_ink, bg);
                assert!(
                    c >= 4.5,
                    "{}: primary button accent_ink on {} contrast {:.2} < 4.5",
                    p.id,
                    state,
                    c
                );
            }

            // Accent text on primary & active surfaces
            for (sname, surface) in [
                ("bg", p.bg),
                ("card_alt", p.card_alt),
                ("seg_active", p.seg_active),
            ] {
                let c = contrast(p.accent, surface);
                assert!(
                    c >= 4.5,
                    "{}: accent on {} contrast {:.2} < 4.5",
                    p.id,
                    sname,
                    c
                );
            }

            // Bad/error semantic text on primary surfaces (catches dark copper.bad regressions)
            for (sname, surface) in [("bg", p.bg), ("card", p.card), ("card_alt", p.card_alt)] {
                let c = contrast(p.bad, surface);
                assert!(
                    c >= 4.5,
                    "{}: bad on {} contrast {:.2} < 4.5",
                    p.id,
                    sname,
                    c
                );
            }

            // Select pill active text
            let seg_c = contrast(p.accent_soft, p.seg_active);
            assert!(
                seg_c >= 4.5,
                "{}: accent_soft on seg_active contrast {:.2} < 4.5",
                p.id,
                seg_c
            );

            // 3. Alpha-composited tone pills across bg_side, card, card_alt (>= 4.5:1)
            let default_tint = if p.is_light { 0x162235 } else { 0xFFFFFF };
            let pill_tones = [
                ("accent", p.accent_soft, p.accent, 0.13_f32),
                ("ok", p.ok_soft, p.ok, 0.12),
                ("warn", p.warn, p.warn, 0.12),
                ("bad", p.bad_soft, p.bad, 0.12),
                ("cyan", p.cyan, p.cyan, 0.12),
                ("default", p.text_muted, default_tint, 0.06),
            ];
            let pill_surfaces = [
                ("bg_side", p.bg_side),
                ("card", p.card),
                ("card_alt", p.card_alt),
            ];
            for (tname, fg, tint, alpha) in pill_tones {
                for (sname, surface) in pill_surfaces {
                    let eff_bg = composite_over(tint, alpha, surface);
                    let c = contrast_rgb(hex_to_rgb(fg), eff_bg);
                    assert!(
                        c >= 4.5,
                        "{}: pill({}) on {} contrast {:.2} < 4.5",
                        p.id,
                        tname,
                        sname,
                        c
                    );
                }
            }

            // Alpha-composited Danger & Ok button resting and hover states (>= 4.5:1)
            let tint_buttons = [
                ("Danger(base)", p.bad_soft, p.bad, 0.10_f32),
                ("Danger(hover)", p.bad_soft, p.bad, 0.19),
                ("Ok(base)", p.ok_soft, p.ok, 0.12),
                ("Ok(hover)", p.ok_soft, p.ok, 0.21),
            ];
            for (bname, fg, tint, alpha) in tint_buttons {
                for (sname, surface) in [("bg", p.bg), ("card", p.card), ("card_alt", p.card_alt)] {
                    let eff_bg = composite_over(tint, alpha, surface);
                    let c = contrast_rgb(hex_to_rgb(fg), eff_bg);
                    assert!(
                        c >= 4.5,
                        "{}: BtnKind::{} on {} contrast {:.2} < 4.5",
                        p.id,
                        bname,
                        sname,
                        c
                    );
                }
            }

            // 4. WCAG 2.2 SC 1.4.11 (>= 3.0:1): UI boundaries (t::border(), modal_border, hover borders)
            for (sname, surface) in [
                ("bg", p.bg),
                ("bg_side", p.bg_side),
                ("card", p.card),
                ("card_alt", p.card_alt),
                ("well", p.well),
                ("btn_sec", p.btn_sec),
            ] {
                let c = contrast(p.border, surface);
                assert!(
                    c >= 3.0,
                    "{}: border on {} contrast {:.2} < 3.0",
                    p.id,
                    sname,
                    c
                );
            }
            for (sname, surface) in [("modal_bg", p.modal_bg), ("bg", p.bg)] {
                let c = contrast(p.modal_border, surface);
                assert!(
                    c >= 3.0,
                    "{}: modal_border on {} contrast {:.2} < 3.0",
                    p.id,
                    sname,
                    c
                );
            }
            // Input hover border (t::accent_soft()) on well and card
            for (sname, surface) in [("well", p.well), ("card", p.card)] {
                let c = contrast(p.accent_soft, surface);
                assert!(
                    c >= 3.0,
                    "{}: input hover border (accent_soft) on {} contrast {:.2} < 3.0",
                    p.id,
                    sname,
                    c
                );
            }
            // Active toggle border (t::accent_soft()) on seg_active and card
            for (sname, surface) in [("seg_active", p.seg_active), ("card", p.card)] {
                let c = contrast(p.accent_soft, surface);
                assert!(
                    c >= 3.0,
                    "{}: active toggle border (accent_soft) on {} contrast {:.2} < 3.0",
                    p.id,
                    sname,
                    c
                );
            }

            // WCAG 2.2 SC 1.4.11 & SC 2.4.7 (>= 3.0:1): per-palette focus_ring on every surface
            for (sname, surface) in [
                ("bg", p.bg),
                ("bg_side", p.bg_side),
                ("card", p.card),
                ("card_alt", p.card_alt),
                ("well", p.well),
                ("muted", p.muted),
                ("sub_card", p.sub_card),
                ("modal_bg", p.modal_bg),
                ("track_bg", p.track_bg),
                ("seg_active", p.seg_active),
                ("btn_sec", p.btn_sec),
            ] {
                let c = contrast(p.focus_ring, surface);
                assert!(
                    c >= 3.0,
                    "{}: focus_ring on {} contrast {:.2} < 3.0",
                    p.id,
                    sname,
                    c
                );
            }

            // 5. WCAG 2.2 SC 1.4.11 / Technique G207 (>= 3.0:1): icon strokes using theme tokens
            let icon_tokens = [
                ("text", p.text),
                ("text_sec", p.text_sec),
                ("text_muted", p.text_muted),
                ("accent_soft", p.accent_soft),
                ("ok_soft", p.ok_soft),
                ("warn", p.warn),
                ("bad_soft", p.bad_soft),
                ("cyan", p.cyan),
            ];
            for (iname, fg) in icon_tokens {
                for (sname, surface) in [
                    ("bg", p.bg),
                    ("bg_side", p.bg_side),
                    ("card", p.card),
                    ("card_alt", p.card_alt),
                ] {
                    let c = contrast(fg, surface);
                    assert!(
                        c >= 3.0,
                        "{}: icon stroke {} on {} contrast {:.2} < 3.0",
                        p.id,
                        iname,
                        sname,
                        c
                    );
                }
            }

            // 6. theme_json() matches Rust Palette constants for muted-foreground, primary, border, input
            let v: serde_json::Value =
                serde_json::from_str(&theme_json_for(*p)).expect("valid theme json");
            for mode in ["light", "dark"] {
                let vars = &v["cssVars"][mode];
                assert_eq!(vars["muted-foreground"], hx(p.text_muted));
                assert_eq!(vars["primary"], hx(p.accent));
                assert_eq!(vars["border"], hx(p.border));
                assert_eq!(vars["input"], hx(p.border));
            }
        }
    }

    #[test]
    fn generated_design_tokens_match_expected_baselines() {
        assert_eq!(PALETTE_GLACIER.focus_ring, 0x818CF8);
        assert_eq!(PALETTE_PORCELAIN.focus_ring, 0x4338CA);
        assert_eq!(MIN_POINTER_TARGET_PX, 24.0);
        assert_eq!(spacing::MD, 8.0);
        assert_eq!(radii::CARD, 12.0);
        assert!(!typography::FONT_SANS.is_empty());
        assert!(!typography::FONT_MONO.is_empty());
        assert!(palette_by_id("glacier").is_some());
        assert!(palette_by_id("porcelain").is_some());
        assert!(palette_by_id("nonexistent").is_none());
    }

    #[test]
    fn select_by_id_updates_active_palette_purely() {
        let original = active_id();
        assert!(select_by_id("porcelain"));
        assert_eq!(active_id(), "porcelain");
        assert!(current().is_light);

        assert!(!select_by_id("nonexistent-palette"));
        assert_eq!(active_id(), "porcelain");

        assert!(select_by_id(original));
        assert_eq!(active_id(), original);
    }
}
