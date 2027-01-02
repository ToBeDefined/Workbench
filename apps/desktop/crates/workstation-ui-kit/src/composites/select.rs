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

fn disabled_pill_opacity() -> f32 {
    0.5
}

fn map_dynamic_pill_options(pairs: Vec<(String, String)>) -> Vec<SelectPillOption> {
    pairs
        .into_iter()
        .map(|(v, l)| SelectPillOption::available(v, l))
        .collect()
}

fn render_interactive_pill(
    v: String,
    l: String,
    selected: ReadSignal<String>,
    on_change: Arc<dyn Fn(String) + 'static>,
    tid: Option<String>,
) -> AnyElement {
    let v2 = v.clone();
    let v_bg = v.clone();
    let v_sel = v.clone();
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
        .on_press(move || on_change(v.clone()))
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
}

pub fn select_pills(
    options: &[(&str, &str)],
    selected: ReadSignal<String>,
    on_change: impl Fn(String) + 'static,
    test_prefix: &str,
) -> View {
    let on_change: Arc<dyn Fn(String) + 'static> = Arc::new(on_change);
    let kids: Vec<AnyElement> = options
        .iter()
        .map(|(v, l)| {
            let tid = pill_test_id(test_prefix, v);
            render_interactive_pill(
                (*v).to_string(),
                (*l).to_string(),
                selected,
                on_change.clone(),
                tid,
            )
        })
        .collect();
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
        .children(kids)
}

pub fn select_pills_labeled(
    group_label: impl Into<SharedString>,
    options: &[(&str, &str)],
    selected: ReadSignal<String>,
    on_change: impl Fn(String) + 'static,
    test_prefix: &str,
) -> View {
    select_pills(options, selected, on_change, test_prefix).label(group_label.into())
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
        pill_test_id(prefix, &self.value).unwrap_or_default()
    }
}

pub fn select_pills_dynamic_rich(
    options_fn: impl Fn() -> Vec<SelectPillOption> + 'static,
    selected: ReadSignal<String>,
    on_change: impl Fn(String) + 'static,
    test_prefix: &str,
) -> View {
    let on_change: Arc<dyn Fn(String) + 'static> = Arc::new(on_change);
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
            SelectPillOption::key,
            move |opt: ReadSignal<SelectPillOption>, _idx: ReadSignal<usize>| -> AnyElement {
                let item_opt = opt.get();
                let tid = pill_test_id(&prefix, &item_opt.value);
                if !item_opt.available {
                    let disabled_pill = view()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .min_h(px(t::MIN_POINTER_TARGET_PX))
                        .min_w(px(t::MIN_POINTER_TARGET_PX))
                        .px(px(10.0))
                        .py(px(t::spacing::XS))
                        .rounded(px(7.5))
                        .opacity(disabled_pill_opacity())
                        .child(
                            text(item_opt.label)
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

                render_interactive_pill(
                    item_opt.value,
                    item_opt.label,
                    selected,
                    on_change.clone(),
                    tid,
                )
            },
        ))
}

pub fn select_pills_dynamic(
    options_fn: impl Fn() -> Vec<(String, String)> + 'static,
    selected: ReadSignal<String>,
    on_change: impl Fn(String) + 'static,
    test_prefix: &str,
) -> View {
    select_pills_dynamic_rich(
        move || map_dynamic_pill_options(options_fn()),
        selected,
        on_change,
        test_prefix,
    )
}

pub fn select_pills_dynamic_labeled(
    group_label: impl Into<SharedString>,
    options_fn: impl Fn() -> Vec<(String, String)> + 'static,
    selected: ReadSignal<String>,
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
    selected: ReadSignal<String>,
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
            selected.read_only(),
            |_| {},
            "filter-task-",
        );
        let _without_prefix = select_pills_full(
            vec![SegmentedOption::new("done", "Done")],
            selected.read_only(),
            |_| {},
            "",
        );
    }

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
    fn map_dynamic_pill_options_marks_all_pairs_available_and_opacity_is_muted() {
        let mapped = map_dynamic_pill_options(vec![
            ("auto".to_string(), "Automatic".to_string()),
            ("manual".to_string(), "Manual".to_string()),
        ]);
        assert_eq!(
            mapped,
            vec![
                SelectPillOption::available("auto", "Automatic"),
                SelectPillOption::available("manual", "Manual"),
            ]
        );
        assert!(map_dynamic_pill_options(Vec::new()).is_empty());
        assert!((disabled_pill_opacity() - 0.5).abs() < f32::EPSILON);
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

    #[test]
    fn select_pills_builders_construct_under_reactive_runtime() {
        let rt = nsh_core::element::reactive::Runtime::default();
        let _guard = rt.enter();
        let selected = signal(String::from("a"));
        let _ = select_pills_labeled(
            "模式",
            &[("a", "自动"), ("b", "手动")],
            selected.read_only(),
            |_| {},
            "mode-",
        );
        let _ = select_pills_dynamic_labeled(
            "设备",
            || vec![("a".to_string(), "iOS".to_string())],
            selected.read_only(),
            |_| {},
            "dev-",
        );
    }
}
