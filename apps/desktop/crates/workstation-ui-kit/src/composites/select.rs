use crate::tokens as t;
use nsh_core::prelude::*;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq)]
struct PillColors {
    bg: AdaptiveColor,
    text: AdaptiveColor,
}

fn pill_test_id(test_prefix: &str, value: &str) -> Option<String> {
    if test_prefix.is_empty() {
        None
    } else {
        Some(format!("{test_prefix}{value}"))
    }
}

fn pill_colors(selected: bool) -> PillColors {
    PillColors {
        bg: if selected {
            t::seg_active()
        } else {
            t::hover_tint(0.0)
        },
        text: if selected {
            t::accent_soft()
        } else {
            t::text_muted()
        },
    }
}

pub fn select_pills(
    options: &[(&str, &str)],
    selected: Signal<String>,
    on_change: impl Fn(String) + 'static,
    test_prefix: &str,
) -> View {
    let opts: Vec<(String, String)> = options
        .iter()
        .map(|(v, l)| (v.to_string(), l.to_string()))
        .collect();
    let on_change = Arc::new(on_change);
    let mut row = view()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .p(px(3.0))
        .rounded(px(t::radii::CARD_SM))
        .bg(t::track_bg())
        .border(px(1.0))
        .border_color(t::hairline());

    let mut kids: Vec<AnyElement> = Vec::new();
    for (v, l) in opts {
        let v2 = v.clone();
        let v_bg = v.clone();
        let v_sel = v.clone();
        let l2 = l.clone();
        let cb = on_change.clone();
        let tid = pill_test_id(test_prefix, &v);
        let item = nsh_base::button()
            .px(px(10.0))
            .py(px(t::spacing::XS))
            .rounded(px(7.5))
            .cursor_pointer()
            .selected(move || selected.get() == v_sel)
            .bg(move || pill_colors(selected.get() == v_bg).bg)
            .transition_all()
            .duration(150.0)
            .ease_bezier(0.23, 1.0, 0.32, 1.0)
            .focus_visible(|s| {
                s.ring(px(t::FOCUS_RING_WIDTH_PX))
                    .ring_color(t::focus_ring())
                    .border_color(t::focus_ring())
            })
            .active(|s| s.scale(0.97))
            .on_press(move || cb(v.clone()))
            .child(
                text(l2)
                    .text_size(px(t::typography::SIZE_SM))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || pill_colors(selected.get() == v2).text),
            );
        let item = match tid {
            Some(ref tid) => item.test_id(tid),
            None => item,
        };
        kids.push(item.into_element());
    }
    row = row.children(kids);
    row
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectPillOption {
    pub value: String,
    pub label: String,
    pub available: bool,
}

impl SelectPillOption {
    pub fn available(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            available: true,
        }
    }

    pub fn unavailable(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            available: false,
        }
    }

    pub fn key(&self) -> String {
        format!("{}|{}|{}", self.value, self.label, self.available)
    }

    pub fn test_id(&self, prefix: &str) -> String {
        if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}{}", self.value)
        }
    }
}

pub fn select_pills_dynamic_rich(
    options_fn: impl Fn() -> Vec<SelectPillOption> + 'static,
    selected: Signal<String>,
    on_change: impl Fn(String) + 'static,
    test_prefix: &str,
) -> View {
    let on_change = Arc::new(on_change);
    let prefix = test_prefix.to_string();
    view()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .p(px(3.0))
        .rounded(px(t::radii::CARD_SM))
        .bg(t::track_bg())
        .border(px(1.0))
        .border_color(t::hairline())
        .child(each(
            options_fn,
            SelectPillOption::key,
            move |opt: ReadSignal<SelectPillOption>, _idx: ReadSignal<usize>| -> AnyElement {
                let item_opt = opt.get();
                let v = item_opt.value;
                let l = item_opt.label;
                let tid = pill_test_id(&prefix, &v);

                if !item_opt.available {
                    let disabled_pill = view()
                        .px(px(10.0))
                        .py(px(t::spacing::XS))
                        .rounded(px(7.5))
                        .opacity(0.5)
                        .child(
                            text(l)
                                .text_size(px(t::typography::SIZE_SM))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t::text_muted()),
                        );
                    let disabled_pill = match tid {
                        Some(ref tid) => disabled_pill.test_id(tid),
                        None => disabled_pill,
                    };
                    return disabled_pill.into_element();
                }

                let v2 = v.clone();
                let v_bg = v.clone();
                let v_sel = v.clone();
                let cb = on_change.clone();
                let item = nsh_base::button()
                    .px(px(10.0))
                    .py(px(t::spacing::XS))
                    .rounded(px(7.5))
                    .cursor_pointer()
                    .selected(move || selected.get() == v_sel)
                    .bg(move || pill_colors(selected.get() == v_bg).bg)
                    .transition_all()
                    .duration(150.0)
                    .ease_bezier(0.23, 1.0, 0.32, 1.0)
                    .focus_visible(|s| {
                        s.ring(px(t::FOCUS_RING_WIDTH_PX))
                            .ring_color(t::focus_ring())
                            .border_color(t::focus_ring())
                    })
                    .active(|s| s.scale(0.97))
                    .on_press(move || cb(v.clone()))
                    .child(
                        text(l)
                            .text_size(px(t::typography::SIZE_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || pill_colors(selected.get() == v2).text),
                    );
                let item = match tid {
                    Some(ref tid) => item.test_id(tid),
                    None => item,
                };
                item.into_element()
            },
        ))
}

pub fn select_pills_dynamic(
    options_fn: impl Fn() -> Vec<(String, String)> + 'static,
    selected: Signal<String>,
    on_change: impl Fn(String) + 'static,
    test_prefix: &str,
) -> View {
    select_pills_dynamic_rich(
        move || {
            options_fn()
                .into_iter()
                .map(|(v, l)| SelectPillOption::available(v, l))
                .collect()
        },
        selected,
        on_change,
        test_prefix,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_pill_option_preserves_availability_metadata() {
        let ok = SelectPillOption::available("omp-rpc", "omp");
        assert_eq!(ok.value, "omp-rpc");
        assert_eq!(ok.label, "omp");
        assert!(ok.available);

        let disabled = SelectPillOption::unavailable("acp", "ACP Agent (未就绪)");
        assert_eq!(disabled.value, "acp");
        assert_eq!(disabled.label, "ACP Agent (未就绪)");
        assert!(!disabled.available);
        assert_ne!(ok, disabled);
    }

    #[test]
    fn select_pill_option_key_and_test_id_distinguish_availability() {
        let ok = SelectPillOption::available("acp", "ACP Agent");
        let disabled = SelectPillOption::unavailable("acp", "ACP Agent");
        assert_ne!(ok.key(), disabled.key());
        assert_eq!(ok.test_id("drv-"), "drv-acp");
        assert_eq!(disabled.test_id("drv-"), "drv-acp");
        assert_eq!(disabled.test_id(""), "");
    }

    #[test]
    fn pill_test_id_handles_empty_and_non_empty_prefixes() {
        assert_eq!(pill_test_id("", "fast"), None);
        assert_eq!(
            pill_test_id("mode-pill-", "fast"),
            Some("mode-pill-fast".to_string())
        );
        assert_eq!(pill_test_id("tab:", ""), Some("tab:".to_string()));
    }

    #[test]
    fn pill_colors_distinguish_selected_and_unselected_states() {
        let selected = pill_colors(true);
        let unselected = pill_colors(false);

        assert_ne!(selected.bg, unselected.bg);
        assert_ne!(selected.text, unselected.text);
        let transparent_light = t::ac(0x162235).opacity(0.0);
        let transparent_dark = t::ac(0xFFFFFF).opacity(0.0);
        assert!(unselected.bg == transparent_light || unselected.bg == transparent_dark);
    }
}
