use crate::tokens as t;
use nsh_core::prelude::*;
use nsh_core::{AccessibilityState, Checked};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
    Ok,
}

#[derive(Clone, Copy)]
enum BtnSize {
    Regular,
    Small,
}

impl BtnSize {
    fn metrics(self) -> (f32, Points, Points) {
        match self {
            Self::Regular => (t::typography::SIZE_CONTROL, px(13.0), px(7.0)),
            Self::Small => (t::typography::SIZE_SM, px(10.0), px(5.0)),
        }
    }
}

struct BtnColors {
    base_bg: AdaptiveColor,
    hover_bg: AdaptiveColor,
    fg: AdaptiveColor,
    border: AdaptiveColor,
    weight: FontWeight,
}

fn btn_colors(kind: BtnKind) -> BtnColors {
    BtnColors {
        base_bg: match kind {
            BtnKind::Primary => t::accent(),
            BtnKind::Secondary => t::btn_sec(),
            BtnKind::Ghost => t::hover_tint(0.0),
            BtnKind::Danger => t::bad().opacity(0.10),
            BtnKind::Ok => t::ok().opacity(0.12),
        },
        hover_bg: match kind {
            BtnKind::Primary => t::accent_hover(),
            BtnKind::Secondary => t::btn_sec_hover(),
            BtnKind::Ghost => t::hover_tint(0.065),
            BtnKind::Danger => t::bad().opacity(0.19),
            BtnKind::Ok => t::ok().opacity(0.21),
        },
        fg: match kind {
            BtnKind::Primary => t::accent_ink(),
            BtnKind::Secondary => t::text(),
            BtnKind::Ghost => t::text_sec(),
            BtnKind::Danger => t::tone_color("bad"),
            BtnKind::Ok => t::tone_color("ok"),
        },
        border: match kind {
            BtnKind::Primary => t::primary_border(),
            BtnKind::Secondary => t::border(),
            BtnKind::Ghost => t::hover_tint(0.0),
            BtnKind::Danger => t::bad().opacity(0.25),
            BtnKind::Ok => t::ok().opacity(0.28),
        },
        weight: match kind {
            BtnKind::Primary => FontWeight::SEMIBOLD,
            _ => FontWeight::MEDIUM,
        },
    }
}

pub fn btn<F>(
    label: impl Into<SharedString>,
    kind: BtnKind,
    test_id: &str,
    on_press: F,
) -> nsh_base::ButtonElement
where
    F: Fn() + 'static,
{
    btn_sized(label, kind, test_id, BtnSize::Regular, on_press)
}

pub fn btn_small<F>(
    label: impl Into<SharedString>,
    kind: BtnKind,
    test_id: &str,
    on_press: F,
) -> nsh_base::ButtonElement
where
    F: Fn() + 'static,
{
    btn_sized(label, kind, test_id, BtnSize::Small, on_press)
}

pub fn btn_small_dyn<F>(
    label: impl IntoReactive<SharedString>,
    kind: BtnKind,
    test_id: &str,
    on_press: F,
) -> nsh_base::ButtonElement
where
    F: Fn() + 'static,
{
    btn_sized_reactive(label, kind, test_id, BtnSize::Small, on_press)
}

pub fn btn_loading<F>(
    label: impl Into<SharedString>,
    busy_label: impl Into<SharedString>,
    busy: Signal<bool>,
    kind: BtnKind,
    test_id: &str,
    on_press: F,
) -> nsh_base::ButtonElement
where
    F: Fn() + 'static,
{
    btn_sized_loading(
        label,
        busy_label,
        busy,
        kind,
        test_id,
        BtnSize::Regular,
        on_press,
    )
}

pub fn btn_small_loading<F>(
    label: impl Into<SharedString>,
    busy_label: impl Into<SharedString>,
    busy: Signal<bool>,
    kind: BtnKind,
    test_id: &str,
    on_press: F,
) -> nsh_base::ButtonElement
where
    F: Fn() + 'static,
{
    btn_sized_loading(
        label,
        busy_label,
        busy,
        kind,
        test_id,
        BtnSize::Small,
        on_press,
    )
}

fn btn_sized_loading<F>(
    label: impl Into<SharedString>,
    busy_label: impl Into<SharedString>,
    busy: Signal<bool>,
    kind: BtnKind,
    test_id: &str,
    size: BtnSize,
    on_press: F,
) -> nsh_base::ButtonElement
where
    F: Fn() + 'static,
{
    let label_s: SharedString = label.into();
    let busy_s: SharedString = busy_label.into();
    let (font_size, pad_x, pad_y) = size.metrics();
    let colors = btn_colors(kind);

    let b = nsh_base::button()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(t::spacing::SM))
        .px(pad_x)
        .py(pad_y)
        .rounded(px(t::radii::INPUT))
        .border_curve(BorderCurve::Continuous)
        .bg(colors.base_bg)
        .border(px(1.0))
        .border_color(colors.border)
        .cursor_pointer()
        .disabled(move || busy.get())
        .opacity(move || if busy.get() { 0.60_f32 } else { 1.0_f32 })
        .accessibility_state(move || AccessibilityState {
            busy: busy.get(),
            disabled: busy.get(),
            ..Default::default()
        })
        .transition_all()
        .duration(160.0)
        .ease_bezier(0.23, 1.0, 0.32, 1.0)
        .hover(move |s| if busy.get() { s } else { s.bg(colors.hover_bg) })
        .focus_visible(|s| {
            s.ring(px(t::FOCUS_RING_WIDTH_PX))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .active(move |s| {
            if busy.get() {
                s
            } else {
                s.scale(0.97).opacity(0.92)
            }
        })
        .on_press(move || {
            if !busy.get() {
                on_press();
            }
        })
        .child(when(
            move || busy.get(),
            move || {
                view()
                    .size(px(6.0))
                    .rounded_full()
                    .bg(colors.fg)
                    .animate_pulse()
                    .flex_none()
                    .into_element()
            },
        ))
        .child(
            text(move || {
                if busy.get() {
                    busy_s.clone()
                } else {
                    label_s.clone()
                }
            })
            .text_size(px(font_size))
            .font_weight(colors.weight)
            .text_color(colors.fg)
            .number_of_lines(1),
        );
    if test_id.is_empty() {
        b
    } else {
        b.test_id(test_id)
    }
}

fn btn_sized<F>(
    label: impl Into<SharedString>,
    kind: BtnKind,
    test_id: &str,
    size: BtnSize,
    on_press: F,
) -> nsh_base::ButtonElement
where
    F: Fn() + 'static,
{
    btn_sized_reactive(label.into(), kind, test_id, size, on_press)
}

fn btn_sized_reactive<F>(
    label: impl IntoReactive<SharedString>,
    kind: BtnKind,
    test_id: &str,
    size: BtnSize,
    on_press: F,
) -> nsh_base::ButtonElement
where
    F: Fn() + 'static,
{
    let (font_size, pad_x, pad_y) = size.metrics();
    let colors = btn_colors(kind);

    let b = nsh_base::button()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(t::spacing::SM))
        .px(pad_x)
        .py(pad_y)
        .rounded(px(t::radii::INPUT))
        .border_curve(BorderCurve::Continuous)
        .bg(colors.base_bg)
        .border(px(1.0))
        .border_color(colors.border)
        .cursor_pointer()
        .transition_all()
        .duration(160.0)
        .ease_bezier(0.23, 1.0, 0.32, 1.0)
        .hover(move |s| s.bg(colors.hover_bg))
        .focus_visible(|s| {
            s.ring(px(t::FOCUS_RING_WIDTH_PX))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .active(|s| s.scale(0.97).opacity(0.92))
        .on_press(on_press)
        .child(
            text(label)
                .text_size(px(font_size))
                .font_weight(colors.weight)
                .text_color(colors.fg)
                .number_of_lines(1),
        );
    if test_id.is_empty() {
        b
    } else {
        b.test_id(test_id)
    }
}

pub fn interactive_row(test_id: &str, on_press: impl Fn() + 'static) -> nsh_base::ButtonElement {
    let b = nsh_base::button()
        .cursor_pointer()
        .focus_visible(|s| {
            s.ring(px(t::FOCUS_RING_WIDTH_PX))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .on_press(on_press);
    if test_id.is_empty() {
        b
    } else {
        b.test_id(test_id)
    }
}

pub fn icon_button<F>(
    icon: Option<AnyElement>,
    visible_label: &str,
    accessible_label: impl Into<SharedString>,
    kind: BtnKind,
    test_id: &str,
    on_press: F,
) -> nsh_base::ButtonElement
where
    F: Fn() + 'static,
{
    let colors = btn_colors(kind);
    let mut b = nsh_base::button()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .px(px(t::spacing::MD))
        .py(px(5.0))
        .rounded(px(t::radii::CONTROL))
        .border_curve(BorderCurve::Continuous)
        .bg(colors.base_bg)
        .border(px(1.0))
        .border_color(colors.border)
        .cursor_pointer()
        .accessibility_label(Some(accessible_label.into()))
        .transition_all()
        .duration(150.0)
        .ease_bezier(0.23, 1.0, 0.32, 1.0)
        .hover(move |s| s.bg(colors.hover_bg))
        .focus_visible(|s| {
            s.ring(px(t::FOCUS_RING_WIDTH_PX))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .active(|s| s.scale(0.97).opacity(0.92))
        .on_press(on_press);
    if let Some(ic) = icon {
        b = b.child(ic);
    }
    if !visible_label.is_empty() {
        b = b.child(
            text(visible_label.to_string())
                .text_size(px(t::typography::SIZE_SM))
                .font_weight(FontWeight::MEDIUM)
                .text_color(colors.fg)
                .number_of_lines(1),
        );
    }
    if test_id.is_empty() {
        b
    } else {
        b.test_id(test_id)
    }
}

pub fn icon_btn(
    aria_label: impl Into<SharedString>,
    test_id: &str,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let b = nsh_base::button()
        .cursor_pointer()
        .accessibility_label(Some(aria_label.into()))
        .focus_visible(|s| {
            s.ring(px(t::FOCUS_RING_WIDTH_PX))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .on_press(on_press);
    if test_id.is_empty() {
        b
    } else {
        b.test_id(test_id)
    }
}

pub fn tab_btn(
    label: impl Into<SharedString>,
    active: impl Fn() -> bool + 'static,
    test_id: &str,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let active = std::rc::Rc::new(active);
    let active_sel = active.clone();
    let active_bd = active.clone();
    let active_tx = active;
    let b = nsh_base::button()
        .role(Some(AccessibilityRole::Tab))
        .selected(move || active_sel())
        .px(px(10.0))
        .py(px(9.0))
        .cursor_pointer()
        .border_b(px(2.0))
        .border_color(move || {
            if active_bd() {
                t::accent()
            } else {
                t::hover_tint(0.0)
            }
        })
        .transition_all()
        .duration(160.0)
        .hover(|s| s.opacity(0.86))
        .focus_visible(|s| {
            s.ring(px(t::FOCUS_RING_WIDTH_PX))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .on_press(on_press)
        .child(
            text(label.into())
                .text_size(px(t::typography::SIZE_CONTROL))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if active_tx() {
                        t::accent_soft()
                    } else {
                        t::text_sec()
                    }
                }),
        );
    if test_id.is_empty() {
        b
    } else {
        b.test_id(test_id)
    }
}

pub fn toggle_btn(
    label: impl IntoReactive<SharedString>,
    active: impl Fn() -> bool + 'static,
    test_id: &str,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let active = std::rc::Rc::new(active);
    let active_bg = active.clone();
    let active_bd = active.clone();
    let active_tx = active.clone();
    let active_a11y = active;
    let b = nsh_base::button()
        .flex_row()
        .items_center()
        .justify_center()
        .px(px(11.0))
        .py(px(5.0))
        .rounded(px(t::radii::CONTROL))
        .cursor_pointer()
        .accessibility_state(move || AccessibilityState {
            pressed: Some(if active_a11y() {
                Checked::True
            } else {
                Checked::False
            }),
            ..Default::default()
        })
        .bg(move || {
            if active_bg() {
                t::seg_active()
            } else {
                t::btn_sec()
            }
        })
        .border(px(1.0))
        .border_color(move || {
            if active_bd() {
                t::accent_soft()
            } else {
                t::border()
            }
        })
        .transition_all()
        .duration(150.0)
        .hover(|s| s.opacity(0.88))
        .focus_visible(|s| {
            s.ring(px(t::FOCUS_RING_WIDTH_PX))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .on_press(on_press)
        .child(
            text(label)
                .text_size(px(t::typography::SIZE_SM))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if active_tx() {
                        t::accent_soft()
                    } else {
                        t::text_sec()
                    }
                }),
        );
    if test_id.is_empty() {
        b
    } else {
        b.test_id(test_id)
    }
}
