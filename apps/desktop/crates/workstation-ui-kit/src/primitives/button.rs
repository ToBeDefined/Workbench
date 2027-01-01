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
    let label_s: SharedString = label.into();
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
            text(label_s)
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

/// Selectable filter chip with a built-in WCAG 2.2 SC 2.5.8 24x24px minimum target floor,
/// centered alignment, programmatic `selected` state, and focus-visible ring.
pub fn chip_button(
    label: impl Into<SharedString>,
    selected: impl Fn() -> bool + 'static,
    test_id: &str,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let selected = std::rc::Rc::new(selected);
    let sel_a11y = selected.clone();
    let sel_bg = selected.clone();
    let sel_bd = selected.clone();
    let sel_tx = selected;
    let b = nsh_base::button()
        .flex_row()
        .items_center()
        .justify_center()
        .min_h(px(t::MIN_POINTER_TARGET_PX))
        .min_w(px(t::MIN_POINTER_TARGET_PX))
        .px(px(8.0))
        .py(px(3.5))
        .rounded(px(7.0))
        .cursor_pointer()
        .selected(move || sel_a11y())
        .bg(move || {
            if sel_bg() {
                t::seg_active()
            } else {
                t::hover_tint(0.0)
            }
        })
        .border(px(1.0))
        .border_color(move || {
            if sel_bd() {
                t::accent().opacity(0.5)
            } else {
                t::hairline()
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
            text(label.into())
                .text_size(px(10.8))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if sel_tx() {
                        t::accent_soft()
                    } else {
                        t::text_muted()
                    }
                })
                .number_of_lines(1),
        );
    if test_id.is_empty() {
        b
    } else {
        b.test_id(test_id)
    }
}

/// Selectable toggle chip with a 24x24px minimum target floor, non-color selection glyph
/// (`✓` when selected, `○` when unselected), and programmatic `.selected(...)` state
/// (WCAG 2.2 SC 1.4.1, SC 2.5.8, SC 4.1.2).
pub fn toggle_chip(
    label: impl Into<SharedString>,
    selected: impl Fn() -> bool + 'static,
    test_id: &str,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let selected = std::rc::Rc::new(selected);
    let sel_a11y = selected.clone();
    let sel_bg = selected.clone();
    let sel_bd = selected.clone();
    let sel_glyph = selected.clone();
    let sel_glyph_col = selected.clone();
    let sel_tx = selected;
    let b = nsh_base::button()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .min_h(px(t::MIN_POINTER_TARGET_PX))
        .min_w(px(t::MIN_POINTER_TARGET_PX))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(7.0))
        .cursor_pointer()
        .selected(move || sel_a11y())
        .bg(move || {
            if sel_bg() {
                t::accent().opacity(0.22)
            } else {
                t::card()
            }
        })
        .border(px(1.0))
        .border_color(move || {
            if sel_bd() {
                t::accent()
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
            text(move || if sel_glyph() { "✓" } else { "○" })
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if sel_glyph_col() {
                        t::accent_soft()
                    } else {
                        t::text_muted()
                    }
                })
                .number_of_lines(1),
        )
        .child(
            text(label.into())
                .text_size(px(10.8))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if sel_tx() {
                        t::accent_soft()
                    } else {
                        t::text_sec()
                    }
                })
                .number_of_lines(1),
        );
    if test_id.is_empty() {
        b
    } else {
        b.test_id(test_id)
    }
}

/// Compact toned row action chip with a built-in WCAG 2.2 SC 2.5.8 24x24px minimum target floor
/// and standard focus-visible ring.
pub fn action_chip(
    label: impl Into<SharedString>,
    tone: &str,
    test_id: &str,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let tone_bg = tone.to_string();
    let tone_fg = tone.to_string();
    let b = nsh_base::button()
        .flex_row()
        .items_center()
        .justify_center()
        .min_h(px(t::MIN_POINTER_TARGET_PX))
        .min_w(px(t::MIN_POINTER_TARGET_PX))
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .bg(move || t::tone_bg(&tone_bg))
        .hover(|s| s.opacity(0.85))
        .focus_visible(|s| {
            s.ring(px(t::FOCUS_RING_WIDTH_PX))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .on_press(on_press)
        .child(
            text(label.into())
                .text_size(px(9.8))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || t::tone_color(&tone_fg))
                .number_of_lines(1),
        );
    if test_id.is_empty() {
        b
    } else {
        b.test_id(test_id)
    }
}

/// Compact toned row action chip with a 24x24px minimum target floor and reactive disabled/busy
/// accessibility semantics that block repeat activation while disabled.
pub fn action_chip_async(
    label: impl Into<SharedString>,
    tone: &str,
    disabled: impl Fn() -> bool + 'static,
    test_id: &str,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let disabled = std::rc::Rc::new(disabled);
    let dis_prop = disabled.clone();
    let dis_op = disabled.clone();
    let dis_a11y = disabled.clone();
    let dis_press = disabled;
    action_chip(label, tone, test_id, move || {
        if !dis_press() {
            on_press();
        }
    })
    .disabled(move || dis_prop())
    .opacity(move || if dis_op() { 0.45_f32 } else { 1.0_f32 })
    .accessibility_state(move || {
        let is_dis = dis_a11y();
        AccessibilityState {
            busy: is_dis,
            disabled: is_dis,
            ..Default::default()
        }
    })
}

/// Async action button with reactive disabled/busy accessibility state, optional busy label,
/// consistent disabled styling, and guarded callback execution (WCAG 2.2 SC 4.1.2).
pub fn async_action_button<F>(
    label: impl IntoReactive<SharedString>,
    busy_label: Option<&str>,
    disabled: impl Fn() -> bool + 'static,
    kind: BtnKind,
    test_id: &str,
    on_press: F,
) -> nsh_base::ButtonElement
where
    F: Fn() + 'static,
{
    async_action_button_sized(
        label,
        busy_label,
        disabled,
        kind,
        test_id,
        BtnSize::Regular,
        on_press,
    )
}

/// Compact variant of [`async_action_button`] for toolbars and secondary action bars.
pub fn async_action_button_small<F>(
    label: impl IntoReactive<SharedString>,
    busy_label: Option<&str>,
    disabled: impl Fn() -> bool + 'static,
    kind: BtnKind,
    test_id: &str,
    on_press: F,
) -> nsh_base::ButtonElement
where
    F: Fn() + 'static,
{
    async_action_button_sized(
        label,
        busy_label,
        disabled,
        kind,
        test_id,
        BtnSize::Small,
        on_press,
    )
}

fn async_action_button_sized<F>(
    label: impl IntoReactive<SharedString>,
    busy_label: Option<&str>,
    disabled: impl Fn() -> bool + 'static,
    kind: BtnKind,
    test_id: &str,
    size: BtnSize,
    on_press: F,
) -> nsh_base::ButtonElement
where
    F: Fn() + 'static,
{
    let disabled = std::rc::Rc::new(disabled);
    let dis_prop = disabled.clone();
    let dis_op = disabled.clone();
    let dis_a11y = disabled.clone();
    let dis_hover = disabled.clone();
    let dis_active = disabled.clone();
    let dis_press = disabled.clone();
    let has_busy_label = busy_label.is_some();
    let busy_s: Option<SharedString> = busy_label.map(|s| s.to_string().into());
    let (font_size, pad_x, pad_y) = size.metrics();
    let colors = btn_colors(kind);

    let mut b = nsh_base::button()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(t::spacing::SM))
        .min_h(px(t::MIN_POINTER_TARGET_PX))
        .px(pad_x)
        .py(pad_y)
        .rounded(px(t::radii::INPUT))
        .border_curve(BorderCurve::Continuous)
        .bg(colors.base_bg)
        .border(px(1.0))
        .border_color(colors.border)
        .cursor_pointer()
        .disabled(move || dis_prop())
        .opacity(move || if dis_op() { 0.55_f32 } else { 1.0_f32 })
        .accessibility_state(move || {
            let is_dis = dis_a11y();
            AccessibilityState {
                busy: has_busy_label && is_dis,
                disabled: is_dis,
                ..Default::default()
            }
        })
        .transition_all()
        .duration(160.0)
        .ease_bezier(0.23, 1.0, 0.32, 1.0)
        .hover(move |s| {
            if dis_hover() {
                s
            } else {
                s.bg(colors.hover_bg)
            }
        })
        .focus_visible(|s| {
            s.ring(px(t::FOCUS_RING_WIDTH_PX))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .active(move |s| {
            if dis_active() {
                s
            } else {
                s.scale(0.97).opacity(0.92)
            }
        })
        .on_press(move || {
            if !dis_press() {
                on_press();
            }
        });

    if let Some(busy_text) = busy_s {
        let dis_dot = disabled.clone();
        let dis_lbl = disabled;
        let label_prop = label.into_reactive();
        b = b
            .child(when(
                move || dis_dot(),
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
                    if dis_lbl() {
                        busy_text.clone()
                    } else {
                        label_prop.get()
                    }
                })
                .text_size(px(font_size))
                .font_weight(colors.weight)
                .text_color(colors.fg)
                .number_of_lines(1),
            );
    } else {
        b = b.child(
            text(label)
                .text_size(px(font_size))
                .font_weight(colors.weight)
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

/// Disclosure button for expanding/collapsing sections in place.
/// Exposes dynamic `expanded` state rather than toggle `pressed` state (WCAG 2.2 SC 4.1.2).
pub fn disclosure_btn(
    label: impl IntoReactive<SharedString>,
    expanded: impl Fn() -> bool + 'static,
    test_id: &str,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let expanded = std::rc::Rc::new(expanded);
    let exp_bg = expanded.clone();
    let exp_bd = expanded.clone();
    let exp_tx = expanded.clone();
    let exp_a11y = expanded;
    let b = nsh_base::button()
        .flex_row()
        .items_center()
        .justify_center()
        .min_h(px(t::MIN_POINTER_TARGET_PX))
        .px(px(11.0))
        .py(px(5.0))
        .rounded(px(t::radii::CONTROL))
        .cursor_pointer()
        .expanded(move || Some(exp_a11y()))
        .bg(move || {
            if exp_bg() {
                t::seg_active()
            } else {
                t::btn_sec()
            }
        })
        .border(px(1.0))
        .border_color(move || {
            if exp_bd() {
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
                    if exp_tx() {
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
