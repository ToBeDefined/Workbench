use crate::primitives::text_label_dyn;
use nsh_core::LiveRegion;
use nsh_core::prelude::*;
use std::rc::Rc;

/// Persistent polite status live-region container (`AccessibilityRole::Status` + `LiveRegion::Polite`).
///
/// Use for non-urgent status updates, loading indicators, and action confirmations
/// (WCAG 2.2 SC 4.1.3, Technique ARIA22 / G199).
pub fn live_status() -> View {
    view()
        .role(AccessibilityRole::Status)
        .accessibility_live_region(|| LiveRegion::Polite)
}

/// Persistent assertive alert live-region container (`AccessibilityRole::Alert` + `LiveRegion::Assertive`).
///
/// Limit to connection loss, blocking errors, and urgent validation alerts
/// (WCAG 2.2 SC 4.1.3, Technique ARIA19).
pub fn live_alert() -> View {
    view()
        .role(AccessibilityRole::Alert)
        .accessibility_live_region(|| LiveRegion::Assertive)
}

fn live_region_semantics(assertive: bool) -> (AccessibilityRole, LiveRegion) {
    if assertive {
        (AccessibilityRole::Alert, LiveRegion::Assertive)
    } else {
        (AccessibilityRole::Status, LiveRegion::Polite)
    }
}

/// Persistent live-region container that switches between `Alert`/`Assertive` and
/// `Status`/`Polite` reactively based on urgency (e.g., toast overlays or exit banners).
pub fn live_region_for_tone(is_assertive: impl Fn() -> bool + 'static) -> View {
    let urgent = Rc::new(is_assertive);
    let urgent_role = urgent.clone();
    view()
        .role(move || live_region_semantics(urgent_role()).0)
        .accessibility_live_region(move || live_region_semantics(urgent()).1)
}

/// Dynamic polite status text node (`AccessibilityRole::Status` + `LiveRegion::Polite`).
pub fn live_text_status(
    label: impl IntoReactive<SharedString>,
    size: f32,
    color: AdaptiveColor,
) -> Text {
    text_label_dyn(label, size, color)
        .role(AccessibilityRole::Status)
        .accessibility_live_region(|| LiveRegion::Polite)
}

/// Dynamic assertive alert text node (`AccessibilityRole::Alert` + `LiveRegion::Assertive`).
pub fn live_text_alert(
    label: impl IntoReactive<SharedString>,
    size: f32,
    color: AdaptiveColor,
) -> Text {
    text_label_dyn(label, size, color)
        .role(AccessibilityRole::Alert)
        .accessibility_live_region(|| LiveRegion::Assertive)
}

/// Returns whether a semantic tone string (`"bad"`, `"ok"`, `"info"`, `"warn"`) should be announced
/// assertively as an alert rather than politely as a status update.
pub fn is_assertive_tone(tone: &str) -> bool {
    tone == "bad"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens as t;

    #[test]
    fn assertive_tone_is_limited_to_bad_errors() {
        assert!(is_assertive_tone("bad"));
        assert!(!is_assertive_tone("ok"));
        assert!(!is_assertive_tone("info"));
        assert!(!is_assertive_tone("warn"));
        assert!(!is_assertive_tone("muted"));
    }

    #[test]
    fn live_region_semantics_maps_assertive_and_polite_pairs() {
        assert_eq!(
            live_region_semantics(true),
            (AccessibilityRole::Alert, LiveRegion::Assertive)
        );
        assert_eq!(
            live_region_semantics(false),
            (AccessibilityRole::Status, LiveRegion::Polite)
        );
    }

    #[test]
    fn live_region_builders_construct_containers_and_text_nodes() {
        let _ = live_status();
        let _ = live_alert();
        let _ = live_region_for_tone(|| true);
        let _ = live_region_for_tone(|| false);
        let _ = live_text_status("Saved", 11.0, t::text());
        let _ = live_text_alert("Disconnected", 11.0, t::bad());
    }
}
