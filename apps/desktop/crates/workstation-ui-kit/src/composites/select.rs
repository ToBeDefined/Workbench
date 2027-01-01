use crate::tokens as t;
use nsh_core::prelude::*;
use std::sync::Arc;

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
        let tid = if test_prefix.is_empty() {
            String::new()
        } else {
            format!("{test_prefix}{v}")
        };
        let item = nsh_base::button()
            .px(px(10.0))
            .py(px(t::spacing::XS))
            .rounded(px(7.5))
            .cursor_pointer()
            .selected(move || selected.get() == v_sel)
            .bg(move || {
                if selected.get() == v_bg {
                    t::seg_active()
                } else {
                    t::hover_tint(0.0)
                }
            })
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
                    .text_color(move || {
                        if selected.get() == v2 {
                            t::accent_soft()
                        } else {
                            t::text_muted()
                        }
                    }),
            );
        let item = if tid.is_empty() {
            item
        } else {
            item.test_id(&tid)
        };
        kids.push(item.into_element());
    }
    row = row.children(kids);
    row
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
            |opt: &(String, String)| format!("{}|{}", opt.0, opt.1),
            move |opt: ReadSignal<(String, String)>, _idx: ReadSignal<usize>| -> AnyElement {
                let (v, l) = opt.get();
                let v2 = v.clone();
                let v_bg = v.clone();
                let v_sel = v.clone();
                let cb = on_change.clone();
                let tid = if prefix.is_empty() {
                    String::new()
                } else {
                    format!("{prefix}{v}")
                };
                let item = nsh_base::button()
                    .px(px(10.0))
                    .py(px(t::spacing::XS))
                    .rounded(px(7.5))
                    .cursor_pointer()
                    .selected(move || selected.get() == v_sel)
                    .bg(move || {
                        if selected.get() == v_bg {
                            t::seg_active()
                        } else {
                            t::hover_tint(0.0)
                        }
                    })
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
                            .text_color(move || {
                                if selected.get() == v2 {
                                    t::accent_soft()
                                } else {
                                    t::text_muted()
                                }
                            }),
                    );
                let item = if tid.is_empty() {
                    item
                } else {
                    item.test_id(&tid)
                };
                item.into_element()
            },
        ))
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
        let tid = if test_prefix.is_empty() {
            String::new()
        } else {
            format!("{test_prefix}{v}")
        };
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
            .bg(move || {
                if selected.get() == v_bg {
                    t::seg_active()
                } else {
                    t::hover_tint(0.0)
                }
            })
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
                    .text_color(move || {
                        if selected.get() == v2 {
                            t::accent_soft()
                        } else {
                            t::text_muted()
                        }
                    }),
            );
        if let Some(badge) = opt.badge {
            item = item.child(badge);
        }
        let item = if tid.is_empty() {
            item
        } else {
            item.test_id(&tid)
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
    }
}
