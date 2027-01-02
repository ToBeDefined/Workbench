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

fn dynamic_option_key(opt: &(String, String)) -> String {
    format!("{}|{}", opt.0, opt.1)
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
        .role(AccessibilityRole::Group)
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
            .flex_row()
            .items_center()
            .justify_center()
            .min_h(px(t::MIN_POINTER_TARGET_PX))
            .min_w(px(t::MIN_POINTER_TARGET_PX))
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

pub fn select_pills_labeled(
    group_label: impl Into<SharedString>,
    options: &[(&str, &str)],
    selected: Signal<String>,
    on_change: impl Fn(String) + 'static,
    test_prefix: &str,
) -> View {
    select_pills(options, selected, on_change, test_prefix).label(group_label.into())
}

pub fn select_pills_dynamic(
    options_fn: impl Fn() -> Vec<(String, String)> + 'static,
    selected: Signal<String>,
    on_change: impl Fn(String) + 'static,
    test_prefix: &str,
) -> View {
    let on_change = Arc::new(on_change);
    let prefix = test_prefix.to_string();
    view()
        .role(AccessibilityRole::Group)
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
            dynamic_option_key,
            move |opt: ReadSignal<(String, String)>, _idx: ReadSignal<usize>| -> AnyElement {
                let (v, l) = opt.get();
                let v2 = v.clone();
                let v_bg = v.clone();
                let v_sel = v.clone();
                let cb = on_change.clone();
                let tid = pill_test_id(&prefix, &v);
                let item = nsh_base::button()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .min_h(px(t::MIN_POINTER_TARGET_PX))
                    .min_w(px(t::MIN_POINTER_TARGET_PX))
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

pub fn select_pills_dynamic_labeled(
    group_label: impl Into<SharedString>,
    options_fn: impl Fn() -> Vec<(String, String)> + 'static,
    selected: Signal<String>,
    on_change: impl Fn(String) + 'static,
    test_prefix: &str,
) -> View {
    select_pills_dynamic(options_fn, selected, on_change, test_prefix).label(group_label.into())
}

pub struct SegmentedOption {
    pub value: String,
    pub label: String,
    pub badge: Option<AnyElement>,
}

impl SegmentedOption {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            badge: None,
        }
    }

    pub fn with_badge(mut self, badge: AnyElement) -> Self {
        self.badge = Some(badge);
        self
    }
}

pub fn select_pills_full(
    options: Vec<SegmentedOption>,
    selected: Signal<String>,
    on_change: impl Fn(String) + 'static,
    test_prefix: &str,
) -> View {
    let on_change = Arc::new(on_change);
    let mut row = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .p(px(3.0))
        .rounded(px(t::radii::CARD_SM))
        .bg(t::track_bg())
        .border(px(1.0))
        .border_color(t::hairline());

    let mut kids: Vec<AnyElement> = Vec::with_capacity(options.len());
    for opt in options {
        let v = opt.value;
        let v2 = v.clone();
        let v_bg = v.clone();
        let v_sel = v.clone();
        let cb = on_change.clone();
        let tid = pill_test_id(test_prefix, &v);
        let mut item = nsh_base::button()
            .flex_1()
            .flex_row()
            .justify_center()
            .items_center()
            .gap(px(t::spacing::XS))
            .py(px(5.0))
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
                text(opt.label)
                    .text_size(px(t::typography::SIZE_SM))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || pill_colors(selected.get() == v2).text),
            );
        if let Some(badge) = opt.badge {
            item = item.child(badge);
        }
        let item = match tid {
            Some(ref tid) => item.test_id(tid),
            None => item,
        };
        kids.push(item.into_element());
    }
    row = row.children(kids);
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segmented_option_builder_defaults_to_no_badge() {
        let opt = SegmentedOption::new("all", "All");
        assert_eq!(opt.value, "all");
        assert_eq!(opt.label, "All");
        assert!(opt.badge.is_none());

        let with_badge = SegmentedOption::new("gates", "Gates").with_badge(view().into_element());
        assert_eq!(with_badge.value, "gates");
        assert_eq!(with_badge.label, "Gates");
        assert!(with_badge.badge.is_some());
    }

    #[test]
    fn select_pills_full_builds_with_and_without_badges_and_prefixes() {
        let rt = nsh_core::element::reactive::Runtime::default();
        let _entered = rt.enter();
        let selected = signal("all".to_string());
        let _with_prefix = select_pills_full(
            vec![
                SegmentedOption::new("all", "All"),
                SegmentedOption::new("gates", "Gates").with_badge(text("2").into_element()),
            ],
            selected,
            |_| {},
            "filter-task-",
        );
        let _without_prefix = select_pills_full(
            vec![SegmentedOption::new("done", "Done")],
            selected,
            |_| {},
            "",
        );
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
    fn dynamic_option_key_formats_value_and_label_with_pipe_separator() {
        let opt = ("auto".to_string(), "Automatic".to_string());
        assert_eq!(dynamic_option_key(&opt), "auto|Automatic");

        let empty = (String::new(), String::new());
        assert_eq!(dynamic_option_key(&empty), "|");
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

    #[test]
    fn select_pills_builders_construct_under_reactive_runtime() {
        let rt = nsh_core::element::reactive::Runtime::default();
        let _guard = rt.enter();
        let selected = signal(String::from("a"));
        let _ = select_pills_labeled(
            "模式",
            &[("a", "自动"), ("b", "手动")],
            selected,
            |_| {},
            "mode-",
        );
        let _ = select_pills_dynamic_labeled(
            "设备",
            || vec![("a".to_string(), "iOS".to_string())],
            selected,
            |_| {},
            "dev-",
        );
    }
}
