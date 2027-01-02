use crate::tokens as t;
use nsh_core::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq)]
struct SurfacePreset {
    bg: AdaptiveColor,
    border_width: f32,
    border_color: AdaptiveColor,
    radius: f32,
    continuous_curve: bool,
    shadow_sm: bool,
}

fn card_preset() -> SurfacePreset {
    SurfacePreset {
        bg: t::card(),
        border_width: 1.0,
        border_color: t::border(),
        radius: t::radii::CARD,
        continuous_curve: true,
        shadow_sm: true,
    }
}

fn flat_card_preset() -> SurfacePreset {
    SurfacePreset {
        bg: t::card(),
        border_width: 1.0,
        border_color: t::hairline(),
        radius: t::radii::CARD_SM,
        continuous_curve: true,
        shadow_sm: false,
    }
}

fn well_preset() -> SurfacePreset {
    SurfacePreset {
        bg: t::well(),
        border_width: 1.0,
        border_color: t::hairline(),
        radius: t::radii::CONTROL,
        continuous_curve: false,
        shadow_sm: false,
    }
}

fn apply_surface_preset(preset: SurfacePreset) -> View {
    let mut v = view()
        .bg(preset.bg)
        .border(px(preset.border_width))
        .border_color(preset.border_color)
        .rounded(px(preset.radius));
    if preset.continuous_curve {
        v = v.border_curve(BorderCurve::Continuous);
    }
    if preset.shadow_sm {
        v = v.shadow_sm();
    }
    v
}

pub fn card() -> View {
    apply_surface_preset(card_preset())
}

pub fn flat_card() -> View {
    apply_surface_preset(flat_card_preset())
}

pub fn well() -> View {
    apply_surface_preset(well_preset())
}

pub fn divider() -> View {
    view().w_full().h(px(1.0)).bg(t::border())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_presets_define_expected_radii_borders_and_elevation() {
        let card = card_preset();
        let flat = flat_card_preset();
        let well = well_preset();

        assert_eq!(card.border_width, 1.0);
        assert_eq!(card.radius, t::radii::CARD);
        assert!(card.continuous_curve);
        assert!(card.shadow_sm);

        assert_eq!(flat.border_width, 1.0);
        assert_eq!(flat.radius, t::radii::CARD_SM);
        assert!(flat.continuous_curve);
        assert!(!flat.shadow_sm);

        assert_eq!(well.border_width, 1.0);
        assert_eq!(well.radius, t::radii::CONTROL);
        assert!(!well.continuous_curve);
        assert!(!well.shadow_sm);
        assert_ne!(card.radius, flat.radius);
        assert_ne!(flat.radius, well.radius);
    }

    #[test]
    fn surface_builders_and_divider_construct_views() {
        let _card = card();
        let _flat = flat_card();
        let _well = well();
        let _divider = divider();
    }
}
