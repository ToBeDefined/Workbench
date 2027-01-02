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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

#[derive(Debug, Clone, Copy, PartialEq)]
struct BtnColors {
    base_bg: AdaptiveColor,
    hover_bg: AdaptiveColor,
    fg: AdaptiveColor,
    border: AdaptiveColor,
    weight: FontWeight,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct BtnLoadingState {
    disabled: bool,
    opacity: f32,
    allows_hover: bool,
    allows_active: bool,
    allows_press: bool,
    accessibility: AccessibilityState,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct TabColors {
    border: AdaptiveColor,
    text: AdaptiveColor,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ToggleColors {
    bg: AdaptiveColor,
    border: AdaptiveColor,
    text: AdaptiveColor,
}

fn resolve_test_id(test_id: &str) -> Option<&str> {
    if test_id.is_empty() {
        None
    } else {
        Some(test_id)
    }
}

fn btn_loading_state(busy: bool) -> BtnLoadingState {
    BtnLoadingState {
        disabled: busy,
        opacity: if busy { 0.60_f32 } else { 1.0_f32 },
        allows_hover: !busy,
        allows_active: !busy,
        allows_press: !busy,
        accessibility: AccessibilityState {
            busy,
            disabled: busy,
            ..Default::default()
        },
    }
}

fn btn_loading_label(busy: bool, label: &SharedString, busy_label: &SharedString) -> SharedString {
    if busy {
        busy_label.clone()
    } else {
        label.clone()
    }
}

fn tab_btn_role() -> AccessibilityRole {
    AccessibilityRole::Tab
}

fn tab_btn_colors(active: bool) -> TabColors {
    TabColors {
        border: if active {
            t::accent()
        } else {
            t::hover_tint(0.0)
        },
        text: if active {
            t::accent_soft()
        } else {
            t::text_sec()
        },
    }
}

fn toggle_btn_a11y_state(active: bool) -> AccessibilityState {
    AccessibilityState {
        pressed: Some(if active {
            Checked::True
        } else {
            Checked::False
        }),
        ..Default::default()
    }
}

fn toggle_btn_colors(active: bool) -> ToggleColors {
    ToggleColors {
        bg: if active {
            t::seg_active()
        } else {
            t::btn_sec()
        },
        border: if active {
            t::accent_soft()
        } else {
            t::border()
        },
        text: if active {
            t::accent_soft()
        } else {
            t::text_sec()
        },
    }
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
    busy: ReadSignal<bool>,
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
    busy: ReadSignal<bool>,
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
    busy: ReadSignal<bool>,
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
        .disabled(move || btn_loading_state(busy.get()).disabled)
        .opacity(move || btn_loading_state(busy.get()).opacity)
        .accessibility_state(move || btn_loading_state(busy.get()).accessibility)
        .transition_all()
        .duration(160.0)
        .ease_bezier(0.23, 1.0, 0.32, 1.0)
        .hover(move |s| {
            if btn_loading_state(busy.get()).allows_hover {
                s.bg(colors.hover_bg)
            } else {
                s
            }
        })
        .focus_visible(|s| {
            s.ring(px(t::FOCUS_RING_WIDTH_PX))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .active(move |s| {
            if btn_loading_state(busy.get()).allows_active {
                s.scale(0.97).opacity(0.92)
            } else {
                s
            }
        })
        .on_press(move || {
            if btn_loading_state(busy.get()).allows_press {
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
            text(move || btn_loading_label(busy.get(), &label_s, &busy_s))
                .text_size(px(font_size))
                .font_weight(colors.weight)
                .text_color(colors.fg)
                .number_of_lines(1),
        );
    match resolve_test_id(test_id) {
        Some(tid) => b.test_id(tid),
        None => b,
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
    match resolve_test_id(test_id) {
        Some(tid) => b.test_id(tid),
        None => b,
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
    match resolve_test_id(test_id) {
        Some(tid) => b.test_id(tid),
        None => b,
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
    match resolve_test_id(test_id) {
        Some(tid) => b.test_id(tid),
        None => b,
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
    match resolve_test_id(test_id) {
        Some(tid) => b.test_id(tid),
        None => b,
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
        .role(Some(tab_btn_role()))
        .selected(move || active_sel())
        .px(px(10.0))
        .py(px(9.0))
        .cursor_pointer()
        .border_b(px(2.0))
        .border_color(move || tab_btn_colors(active_bd()).border)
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
                .text_color(move || tab_btn_colors(active_tx()).text),
        );
    match resolve_test_id(test_id) {
        Some(tid) => b.test_id(tid),
        None => b,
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
        .accessibility_state(move || toggle_btn_a11y_state(active_a11y()))
        .bg(move || toggle_btn_colors(active_bg()).bg)
        .border(px(1.0))
        .border_color(move || toggle_btn_colors(active_bd()).border)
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
                .text_color(move || toggle_btn_colors(active_tx()).text),
        );
    match resolve_test_id(test_id) {
        Some(tid) => b.test_id(tid),
        None => b,
    }
}

fn chip_button_colors(selected: bool) -> ToggleColors {
    ToggleColors {
        bg: if selected {
            t::seg_active()
        } else {
            t::hover_tint(0.0)
        },
        border: if selected {
            t::accent().opacity(0.5)
        } else {
            t::hairline()
        },
        text: if selected {
            t::accent_soft()
        } else {
            t::text_muted()
        },
    }
}

fn toggle_chip_colors(selected: bool) -> ToggleColors {
    ToggleColors {
        bg: if selected {
            t::accent().opacity(0.22)
        } else {
            t::card()
        },
        border: if selected { t::accent() } else { t::border() },
        text: if selected {
            t::accent_soft()
        } else {
            t::text_sec()
        },
    }
}

fn toggle_chip_glyph(selected: bool) -> &'static str {
    if selected { "✓" } else { "○" }
}

fn toggle_chip_glyph_color(selected: bool) -> AdaptiveColor {
    if selected {
        t::accent_soft()
    } else {
        t::text_muted()
    }
}

fn action_chip_async_state(disabled: bool) -> (f32, AccessibilityState) {
    (
        if disabled { 0.45_f32 } else { 1.0_f32 },
        AccessibilityState {
            busy: disabled,
            disabled,
            ..Default::default()
        },
    )
}

fn async_action_state(disabled: bool, has_busy_label: bool) -> (f32, AccessibilityState) {
    (
        if disabled { 0.55_f32 } else { 1.0_f32 },
        AccessibilityState {
            busy: has_busy_label && disabled,
            disabled,
            ..Default::default()
        },
    )
}

fn disclosure_btn_colors(expanded: bool) -> ToggleColors {
    toggle_btn_colors(expanded)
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
        .bg(move || chip_button_colors(sel_bg()).bg)
        .border(px(1.0))
        .border_color(move || chip_button_colors(sel_bd()).border)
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
                .text_color(move || chip_button_colors(sel_tx()).text)
                .number_of_lines(1),
        );
    match resolve_test_id(test_id) {
        Some(tid) => b.test_id(tid),
        None => b,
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
        .bg(move || toggle_chip_colors(sel_bg()).bg)
        .border(px(1.0))
        .border_color(move || toggle_chip_colors(sel_bd()).border)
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
            text(move || toggle_chip_glyph(sel_glyph()))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || toggle_chip_glyph_color(sel_glyph_col()))
                .number_of_lines(1),
        )
        .child(
            text(label.into())
                .text_size(px(10.8))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || toggle_chip_colors(sel_tx()).text)
                .number_of_lines(1),
        );
    match resolve_test_id(test_id) {
        Some(tid) => b.test_id(tid),
        None => b,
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
    match resolve_test_id(test_id) {
        Some(tid) => b.test_id(tid),
        None => b,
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
    .opacity(move || action_chip_async_state(dis_op()).0)
    .accessibility_state(move || action_chip_async_state(dis_a11y()).1)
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
        .opacity(move || async_action_state(dis_op(), has_busy_label).0)
        .accessibility_state(move || async_action_state(dis_a11y(), has_busy_label).1)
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

    match resolve_test_id(test_id) {
        Some(tid) => b.test_id(tid),
        None => b,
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
        .bg(move || disclosure_btn_colors(exp_bg()).bg)
        .border(px(1.0))
        .border_color(move || disclosure_btn_colors(exp_bd()).border)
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
                .text_color(move || disclosure_btn_colors(exp_tx()).text),
        );
    match resolve_test_id(test_id) {
        Some(tid) => b.test_id(tid),
        None => b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn btn_size_metrics_match_regular_and_small_presets() {
        let (reg_font, reg_px, reg_py) = BtnSize::Regular.metrics();
        assert_eq!(reg_font, t::typography::SIZE_CONTROL);
        assert_eq!(reg_px, px(13.0));
        assert_eq!(reg_py, px(7.0));

        let (sm_font, sm_px, sm_py) = BtnSize::Small.metrics();
        assert_eq!(sm_font, t::typography::SIZE_SM);
        assert_eq!(sm_px, px(10.0));
        assert_eq!(sm_py, px(5.0));
    }

    #[test]
    fn btn_colors_cover_all_button_kinds_and_weights() {
        let primary = btn_colors(BtnKind::Primary);
        let secondary = btn_colors(BtnKind::Secondary);
        let ghost = btn_colors(BtnKind::Ghost);
        let danger = btn_colors(BtnKind::Danger);
        let ok = btn_colors(BtnKind::Ok);

        assert_eq!(primary.weight, FontWeight::SEMIBOLD);
        assert_eq!(secondary.weight, FontWeight::MEDIUM);
        assert_eq!(ghost.weight, FontWeight::MEDIUM);
        assert_eq!(danger.weight, FontWeight::MEDIUM);
        assert_eq!(ok.weight, FontWeight::MEDIUM);

        assert_ne!(primary.base_bg, primary.hover_bg);
        assert_ne!(secondary.base_bg, secondary.hover_bg);
        assert_ne!(ghost.base_bg, ghost.hover_bg);
        let transparent_light = t::ac(0x162235).opacity(0.0);
        let transparent_dark = t::ac(0xFFFFFF).opacity(0.0);
        assert!(ghost.base_bg == transparent_light || ghost.base_bg == transparent_dark);
        assert_eq!(ghost.base_bg, ghost.border);
        assert_ne!(danger.base_bg, danger.hover_bg);
        assert_ne!(ok.base_bg, ok.hover_bg);
        assert_ne!(danger.fg, ok.fg);
    }

    #[test]
    fn resolve_test_id_omits_empty_and_preserves_non_empty() {
        assert_eq!(resolve_test_id(""), None);
        assert_eq!(resolve_test_id("save-btn"), Some("save-btn"));
    }

    #[test]
    fn btn_loading_state_gates_press_hover_active_and_a11y_when_busy() {
        let idle = btn_loading_state(false);
        assert!(!idle.disabled);
        assert_eq!(idle.opacity, 1.0_f32);
        assert!(idle.allows_hover);
        assert!(idle.allows_active);
        assert!(idle.allows_press);
        assert!(!idle.accessibility.busy);
        assert!(!idle.accessibility.disabled);

        let busy = btn_loading_state(true);
        assert!(busy.disabled);
        assert_eq!(busy.opacity, 0.60_f32);
        assert!(!busy.allows_hover);
        assert!(!busy.allows_active);
        assert!(!busy.allows_press);
        assert!(busy.accessibility.busy);
        assert!(busy.accessibility.disabled);
    }

    #[test]
    fn btn_loading_label_switches_between_idle_and_busy_text() {
        let idle_label = SharedString::from("Save");
        let busy_label = SharedString::from("Saving...");
        assert_eq!(
            btn_loading_label(false, &idle_label, &busy_label),
            idle_label
        );
        assert_eq!(
            btn_loading_label(true, &idle_label, &busy_label),
            busy_label
        );
    }

    #[test]
    fn tab_btn_role_and_colors_reflect_selection_state() {
        assert_eq!(tab_btn_role(), AccessibilityRole::Tab);

        let active = tab_btn_colors(true);
        let inactive = tab_btn_colors(false);
        assert_ne!(active.border, inactive.border);
        assert_ne!(active.text, inactive.text);
        let transparent_light = t::ac(0x162235).opacity(0.0);
        let transparent_dark = t::ac(0xFFFFFF).opacity(0.0);
        assert!(inactive.border == transparent_light || inactive.border == transparent_dark);
    }

    #[test]
    fn toggle_btn_a11y_state_and_colors_reflect_pressed_state() {
        let active_a11y = toggle_btn_a11y_state(true);
        let inactive_a11y = toggle_btn_a11y_state(false);
        assert_eq!(active_a11y.pressed, Some(Checked::True));
        assert_eq!(inactive_a11y.pressed, Some(Checked::False));

        let active = toggle_btn_colors(true);
        let inactive = toggle_btn_colors(false);
        assert_ne!(active.bg, inactive.bg);
        assert_ne!(active.border, inactive.border);
        assert_ne!(active.text, inactive.text);
    }

    #[test]
    fn btn_small_and_btn_small_dyn_build_with_optional_test_ids() {
        let rt = nsh_core::element::reactive::Runtime::default();
        let _entered = rt.enter();
        let label = signal("Run".to_string());
        let _static_btn = btn_small("Save", BtnKind::Primary, "btn-save", || {});
        let _dyn_with_id = btn_small_dyn(
            move || SharedString::from(label.get()),
            BtnKind::Secondary,
            "btn-run",
            || {},
        );
        let _dyn_without_id = btn_small_dyn(SharedString::from("Close"), BtnKind::Ghost, "", || {});
    }

    #[test]
    fn chip_and_toggle_chip_helpers_distinguish_selected_state() {
        let chip_sel = chip_button_colors(true);
        let chip_unsel = chip_button_colors(false);
        assert_ne!(chip_sel.bg, chip_unsel.bg);
        assert_ne!(chip_sel.border, chip_unsel.border);
        assert_ne!(chip_sel.text, chip_unsel.text);

        let tog_sel = toggle_chip_colors(true);
        let tog_unsel = toggle_chip_colors(false);
        assert_ne!(tog_sel.bg, tog_unsel.bg);
        assert_ne!(tog_sel.border, tog_unsel.border);
        assert_ne!(tog_sel.text, tog_unsel.text);
        assert_eq!(toggle_chip_glyph(true), "✓");
        assert_eq!(toggle_chip_glyph(false), "○");
        assert_ne!(
            toggle_chip_glyph_color(true),
            toggle_chip_glyph_color(false)
        );
    }

    #[test]
    fn async_action_and_disclosure_helpers_reflect_a11y_state() {
        let (chip_idle_op, chip_idle_a11y) = action_chip_async_state(false);
        assert_eq!(chip_idle_op, 1.0_f32);
        assert!(!chip_idle_a11y.disabled);
        assert!(!chip_idle_a11y.busy);

        let (chip_busy_op, chip_busy_a11y) = action_chip_async_state(true);
        assert_eq!(chip_busy_op, 0.45_f32);
        assert!(chip_busy_a11y.disabled);
        assert!(chip_busy_a11y.busy);

        let (idle_op, idle_a11y) = async_action_state(false, true);
        assert_eq!(idle_op, 1.0_f32);
        assert!(!idle_a11y.disabled);
        assert!(!idle_a11y.busy);

        let (dis_only_op, dis_only_a11y) = async_action_state(true, false);
        assert_eq!(dis_only_op, 0.55_f32);
        assert!(dis_only_a11y.disabled);
        assert!(!dis_only_a11y.busy);

        let (busy_op, busy_a11y) = async_action_state(true, true);
        assert_eq!(busy_op, 0.55_f32);
        assert!(busy_a11y.disabled);
        assert!(busy_a11y.busy);

        assert_eq!(disclosure_btn_colors(true), toggle_btn_colors(true));
        assert_eq!(disclosure_btn_colors(false), toggle_btn_colors(false));
    }

    #[test]
    fn accessible_button_builders_construct_with_and_without_test_ids() {
        let rt = nsh_core::element::reactive::Runtime::default();
        let _guard = rt.enter();
        let _ = btn("Save", BtnKind::Primary, "btn-save", || {});
        let _ = btn("Cancel", BtnKind::Secondary, "", || {});
        let _ = btn_small("Copy", BtnKind::Ghost, "btn-copy", || {});
        let _ = btn_loading(
            "Apply",
            "Applying...",
            signal(false).read_only(),
            BtnKind::Primary,
            "btn-apply",
            || {},
        );
        let _ = interactive_row("row-1", || {});
        let _ = interactive_row("", || {});
        let _ = icon_button(None, "Run", "Run task", BtnKind::Ok, "btn-run", || {});
        let _ = icon_btn("Close", "btn-close", || {});
        let _ = icon_btn("Close", "", || {});
        let _ = tab_btn("Overview", || true, "tab-overview", || {});
        let _ = toggle_btn("Follow", || true, "toggle-follow", || {});
        let _ = chip_button("All", || true, "chip-all", || {});
        let _ = chip_button("All", || false, "", || {});
        let _ = toggle_chip("dep-a", || true, "toggle-dep-a", || {});
        let _ = toggle_chip("dep-b", || false, "", || {});
        let _ = action_chip("Stage", "ok", "chip-stage", || {});
        let _ = action_chip("Discard", "bad", "", || {});
        let _ = action_chip_async("Stage", "ok", || false, "chip-stage-async", || {});
        let _ = async_action_button(
            "Create Draft PR",
            Some("Creating..."),
            || true,
            BtnKind::Primary,
            "btn-create-draft",
            || {},
        );
        let _ = async_action_button("Submit", None, || true, BtnKind::Secondary, "", || {});
        let _ = async_action_button_small(
            "Refresh",
            Some("Refreshing..."),
            || false,
            BtnKind::Ghost,
            "btn-refresh",
            || {},
        );
        let _ = disclosure_btn("Advanced", || true, "btn-advanced", || {});
        let _ = disclosure_btn("Advanced", || false, "", || {});
    }
}
