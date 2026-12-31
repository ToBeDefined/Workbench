use crate::theme as t;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use nsh_core::{AccessibilityState, Checked};
use std::sync::{Arc, OnceLock};

pub const MIN_POINTER_TARGET_PX: f32 = 24.0;

pub fn notice_tone_prefix(tone: &str) -> &'static str {
    match tone {
        "ok" => "✓ 成功",
        "warn" => "! 警告",
        "bad" => "× 错误",
        _ => "i 提示",
    }
}

pub fn sh(s: impl Into<String>) -> SharedString {
    s.into().into()
}

pub fn text_label(s: impl Into<SharedString>, size: f32, color: AdaptiveColor) -> Text {
    text(s.into())
        .text_size(px(size))
        .text_color(color)
        .line_height(px(size * 1.38))
}

pub fn mono_label(s: impl Into<SharedString>, size: f32, color: AdaptiveColor) -> Text {
    text(s.into())
        .text_size(px(size))
        .text_color(color)
        .font_family("SF Mono, Menlo, monospace")
}

pub fn heading(s: impl Into<SharedString>, size: f32) -> Text {
    text(s.into())
        .text_size(px(size))
        .text_color(t::text())
        .font_weight(FontWeight::SEMIBOLD)
        .line_height(px(size * 1.28))
}

pub fn dot(hex: u32, size: f32) -> View {
    view()
        .size(px(size))
        .rounded_full()
        .bg(t::ac(hex))
        .flex_none()
}

pub fn dot_tone(tone: &str, size: f32) -> View {
    view()
        .size(px(size))
        .rounded_full()
        .bg(t::tone_color(tone))
        .flex_none()
        .transition_colors()
        .duration(200.0)
}

pub fn text_label_dyn(
    label: impl IntoReactive<SharedString>,
    size: f32,
    color: AdaptiveColor,
) -> Text {
    text(label)
        .text_size(px(size))
        .text_color(color)
        .font_weight(FontWeight::MEDIUM)
        .line_height(px(size * 1.3))
}

pub fn pill(label: impl IntoReactive<SharedString>, tone: &str) -> View {
    let tone_s = tone.to_string();
    let tone_c = tone_s.clone();
    view()
        .flex_row()
        .items_center()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .bg(move || t::tone_bg(&tone_s))
        .flex_none()
        .child(
            text(label)
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || t::tone_color(&tone_c))
                .number_of_lines(1),
        )
}

pub fn pill_dynamic(
    label: impl IntoReactive<SharedString>,
    tone_fn: impl Fn() -> &'static str + 'static,
) -> View {
    let tf = std::rc::Rc::new(tone_fn);
    let tf_bg = tf.clone();
    let tf_fg = tf;
    view()
        .flex_row()
        .items_center()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .bg(move || t::tone_bg(tf_bg()))
        .flex_none()
        .transition_colors()
        .duration(160.0)
        .child(
            text(label)
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || t::tone_color(tf_fg()))
                .number_of_lines(1),
        )
}

pub fn card() -> View {
    view()
        .bg(t::card())
        .border(px(1.0))
        .border_color(t::border())
        .rounded(px(12.0))
        .border_curve(BorderCurve::Continuous)
        .shadow_sm()
}

pub fn flat_card() -> View {
    view()
        .bg(t::card())
        .border(px(1.0))
        .border_color(t::hairline())
        .rounded(px(10.0))
        .border_curve(BorderCurve::Continuous)
}

pub fn well() -> View {
    view()
        .bg(t::well())
        .border(px(1.0))
        .border_color(t::hairline())
        .rounded(px(8.0))
}

pub fn kbd_hint(label: &str) -> View {
    view()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(5.0))
        .bg(t::hover_tint(0.05))
        .border(px(1.0))
        .border_color(t::hairline())
        .flex_none()
        .child(mono_label(label.to_string(), 10.0, t::text_muted()))
}

pub fn icon_glyph(glyph: &str, color: AdaptiveColor, size: f32) -> Text {
    text(glyph.to_string())
        .text_size(px(size))
        .text_color(color)
        .w(px(size + 4.0))
        .text_center()
        .flex_none()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
    Ok,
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
    btn_sized(label, kind, test_id, 12.5, px(13.0), px(7.0), on_press)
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
    btn_sized(label, kind, test_id, 11.5, px(10.0), px(5.0), on_press)
}

fn btn_sized<F>(
    label: impl Into<SharedString>,
    kind: BtnKind,
    test_id: &str,
    font_size: f32,
    pad_x: Points,
    pad_y: Points,
    on_press: F,
) -> nsh_base::ButtonElement
where
    F: Fn() + 'static,
{
    let label_s: SharedString = label.into();
    let base_bg = match kind {
        BtnKind::Primary => t::accent(),
        BtnKind::Secondary => t::btn_sec(),
        BtnKind::Ghost => t::hover_tint(0.0),
        BtnKind::Danger => t::bad().opacity(0.10),
        BtnKind::Ok => t::ok().opacity(0.12),
    };
    let hover_bg = match kind {
        BtnKind::Primary => t::accent_hover(),
        BtnKind::Secondary => t::btn_sec_hover(),
        BtnKind::Ghost => t::hover_tint(0.065),
        BtnKind::Danger => t::bad().opacity(0.19),
        BtnKind::Ok => t::ok().opacity(0.21),
    };
    let fg = match kind {
        BtnKind::Primary => t::accent_ink(),
        BtnKind::Secondary => t::text(),
        BtnKind::Ghost => t::text_sec(),
        BtnKind::Danger => t::tone_color("bad"),
        BtnKind::Ok => t::tone_color("ok"),
    };
    let border_c = match kind {
        BtnKind::Primary => t::primary_border(),
        BtnKind::Secondary => t::border(),
        BtnKind::Ghost => t::hover_tint(0.0),
        BtnKind::Danger => t::bad().opacity(0.25),
        BtnKind::Ok => t::ok().opacity(0.28),
    };
    let weight = match kind {
        BtnKind::Primary => FontWeight::SEMIBOLD,
        _ => FontWeight::MEDIUM,
    };

    let b = nsh_base::button()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .px(pad_x)
        .py(pad_y)
        .rounded(px(9.0))
        .border_curve(BorderCurve::Continuous)
        .bg(base_bg)
        .border(px(1.0))
        .border_color(border_c)
        .cursor_pointer()
        .transition_all()
        .duration(160.0)
        .ease_bezier(0.23, 1.0, 0.32, 1.0)
        .hover(move |s| s.bg(hover_bg))
        .focus_visible(|s| {
            s.ring(px(2.0))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .active(|s| s.scale(0.97).opacity(0.92))
        .on_press(on_press)
        .child(
            text(label_s)
                .text_size(px(font_size))
                .font_weight(weight)
                .text_color(fg)
                .number_of_lines(1),
        );
    if test_id.is_empty() {
        b
    } else {
        b.test_id(test_id)
    }
}

pub fn field_label(label: impl Into<SharedString>) -> Text {
    text(label.into())
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t::text_sec())
}

fn text_field_inner(
    label: &str,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    height: f32,
) -> Input {
    nsh_base::input()
        .label(label.to_string())
        .value(value)
        .placeholder(placeholder.to_string())
        .on_change(move |s: &str| value.set(s.to_string()))
        .multiline(multiline)
        .w_full()
        .h(px(height))
        .px(px(11.0))
        .py(px(8.0))
        .bg(t::well())
        .text_color(t::text())
        .placeholder_color(t::hsla(t::current().text_muted))
        .caret_color(t::hsla(t::current().accent))
        .selection_color(t::hsla_op(t::current().accent, 0.28))
        .text_size(px(13.0))
        .rounded(px(9.0))
        .border(px(1.0))
        .border_color(t::border())
        .transition_all()
        .duration(160.0)
        .hover(|s| s.border_color(t::accent_soft()))
        .focus(|s| {
            s.border_color(t::focus_ring())
                .ring(px(2.5))
                .ring_color(t::focus_ring())
        })
        .test_id(test_id)
}

pub fn labeled_text_field(
    label: &str,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    height: f32,
) -> View {
    labeled_text_field_with(label, value, placeholder, test_id, multiline, height, |i| i)
}

pub fn labeled_text_field_with(
    label: &str,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    height: f32,
    configure: impl FnOnce(Input) -> Input,
) -> View {
    view()
        .w_full()
        .flex_col()
        .gap(px(5.0))
        .child(field_label(label.to_string()))
        .child(configure(text_field_inner(
            label,
            value,
            placeholder,
            test_id,
            multiline,
            height,
        )))
}

pub fn labeled_text_field_inline(
    label: &str,
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    height: f32,
) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(field_label(label.to_string()).flex_none())
        .child(
            text_field_inner(label, value, placeholder, test_id, false, height)
                .flex_1()
                .min_w(px(0.0)),
        )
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
        .rounded(px(10.0))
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
            .py(px(4.0))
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
                s.ring(px(2.0))
                    .ring_color(t::focus_ring())
                    .border_color(t::focus_ring())
            })
            .active(|s| s.scale(0.97))
            .on_press(move || cb(v.clone()))
            .child(
                text(l2)
                    .text_size(px(11.5))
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

pub fn kv_row(label: &str, value: impl IntoReactive<SharedString>) -> View {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .py(px(4.0))
        .gap(px(12.0))
        .child(
            text_label(label.to_string(), 12.0, t::text_muted())
                .w(px(110.0))
                .flex_none(),
        )
        .child(
            text(value)
                .text_size(px(12.0))
                .text_color(t::text())
                .flex_1()
                .select_text(),
        )
}

pub fn empty_state(_icon: &str, title: &str, subtitle: &str) -> View {
    view()
        .flex_1()
        .min_h(px(220.0))
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .py(px(30.0))
        .child(brand_tile(46.0))
        .child(heading(title.to_string(), 15.0))
        .child(text_label(subtitle.to_string(), 12.0, t::text_muted()).text_center())
}

pub fn modal_card(
    open: impl IntoReactive<bool>,
    test_id: &str,
    width: f32,
    max_height: f32,
    on_dismiss: impl Fn() + 'static,
    body: impl Fn() -> AnyElement + 'static,
) -> AnyElement {
    let body = Arc::new(body);
    let on_dismiss = Arc::new(on_dismiss);
    let test_id_s = test_id.to_string();
    let backdrop_tid = format!("{test_id}-backdrop");
    when(open, move || {
        let body = body.clone();
        let on_dismiss = on_dismiss.clone();
        let m = motion().entering(MotionPreset::ZoomIn);
        nsh_base::dialog()
            .close_on_escape(false)
            .auto_focus(true)
            .child(
                view()
                    .absolute()
                    .inset(px(0.0))
                    .w_full()
                    .h_full()
                    .z_index(2000)
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .child(
                        view()
                            .absolute()
                            .inset(px(0.0))
                            .w_full()
                            .h_full()
                            .bg(t::ac(0x000000).opacity(0.62))
                            .test_id(&backdrop_tid)
                            .on_press(move || on_dismiss()),
                    )
                    .child(
                        card()
                            .w(px(width))
                            .max_w(px(width))
                            .max_h(px(max_height))
                            .z_index(1)
                            .bg(t::modal_bg())
                            .border_color(t::modal_border())
                            .rounded(px(14.0))
                            .shadow_2xl()
                            .overflow_hidden()
                            .bind_motion(&m)
                            .child(body()),
                    )
                    .test_id(&test_id_s),
            )
            .into_element()
    })
    .into_element()
}

pub fn modal_header(
    title: &str,
    subtitle: &str,
    close: impl Fn() + 'static,
    test_id: &str,
) -> View {
    let close_label = format!("关闭 {}", title);
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(22.0))
        .py(px(16.0))
        .border_b(px(1.0))
        .border_color(t::hairline())
        .child(
            view()
                .flex_col()
                .gap(px(3.0))
                .child(heading(title.to_string(), 16.0))
                .when(!subtitle.is_empty(), |v| {
                    v.child(text_label(subtitle.to_string(), 12.0, t::text_muted()))
                }),
        )
        .child(icon_button(
            Some(icon_glyph("✕", t::text_sec(), 12.0).into_element()),
            "关闭",
            close_label,
            BtnKind::Ghost,
            test_id,
            close,
        ))
}

pub fn some_sh(s: impl Into<String>) -> Option<SharedString> {
    Some(SharedString::from(s.into()))
}

pub fn interactive_row(test_id: &str, on_press: impl Fn() + 'static) -> nsh_base::ButtonElement {
    let b = nsh_base::button()
        .cursor_pointer()
        .focus_visible(|s| {
            s.ring(px(2.0))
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
    let base_bg = match kind {
        BtnKind::Primary => t::accent(),
        BtnKind::Secondary => t::btn_sec(),
        BtnKind::Ghost => t::hover_tint(0.0),
        BtnKind::Danger => t::bad().opacity(0.10),
        BtnKind::Ok => t::ok().opacity(0.12),
    };
    let hover_bg = match kind {
        BtnKind::Primary => t::accent_hover(),
        BtnKind::Secondary => t::btn_sec_hover(),
        BtnKind::Ghost => t::hover_tint(0.065),
        BtnKind::Danger => t::bad().opacity(0.19),
        BtnKind::Ok => t::ok().opacity(0.21),
    };
    let fg = match kind {
        BtnKind::Primary => t::accent_ink(),
        BtnKind::Secondary => t::text(),
        BtnKind::Ghost => t::text_sec(),
        BtnKind::Danger => t::tone_color("bad"),
        BtnKind::Ok => t::tone_color("ok"),
    };
    let border_c = match kind {
        BtnKind::Primary => t::primary_border(),
        BtnKind::Secondary => t::border(),
        BtnKind::Ghost => t::hover_tint(0.0),
        BtnKind::Danger => t::bad().opacity(0.25),
        BtnKind::Ok => t::ok().opacity(0.28),
    };
    let mut b = nsh_base::button()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .px(px(8.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .border_curve(BorderCurve::Continuous)
        .bg(base_bg)
        .border(px(1.0))
        .border_color(border_c)
        .cursor_pointer()
        .accessibility_label(Some(accessible_label.into()))
        .transition_all()
        .duration(150.0)
        .ease_bezier(0.23, 1.0, 0.32, 1.0)
        .hover(move |s| s.bg(hover_bg))
        .focus_visible(|s| {
            s.ring(px(2.0))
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
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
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
            s.ring(px(2.0))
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
            s.ring(px(2.0))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .on_press(on_press)
        .child(
            text(label.into())
                .text_size(px(12.5))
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
        .rounded(px(8.0))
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
            s.ring(px(2.0))
                .ring_color(t::focus_ring())
                .border_color(t::focus_ring())
        })
        .on_press(on_press)
        .child(
            text(label)
                .text_size(px(11.5))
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

pub fn svg_icon(svg_markup: &str, size: f32) -> Svg {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let uri = format!(
        "data:image/svg+xml;base64,{}",
        STANDARD.encode(svg_markup.as_bytes())
    );
    svg(ImageSrc::from(uri)).w(px(size)).h(px(size)).flex_none()
}

static BRAND_MARK_URI: OnceLock<String> = OnceLock::new();
static BRAND_TILE_URI: OnceLock<String> = OnceLock::new();

fn cached_svg_uri(slot: &'static OnceLock<String>, svg_markup: &str) -> &'static str {
    use base64::{Engine, engine::general_purpose::STANDARD};
    slot.get_or_init(|| {
        format!(
            "data:image/svg+xml;base64,{}",
            STANDARD.encode(svg_markup.as_bytes())
        )
    })
    .as_str()
}

pub fn brand_mark(size: f32) -> Svg {
    svg(ImageSrc::from(cached_svg_uri(
        &BRAND_MARK_URI,
        include_str!("../assets/logo-mark.svg"),
    )))
    .w(px(size))
    .h(px(size))
    .flex_none()
}

pub fn brand_tile(size: f32) -> Svg {
    svg(ImageSrc::from(cached_svg_uri(
        &BRAND_TILE_URI,
        include_str!("../assets/logo-mark-on-tile.svg"),
    )))
    .w(px(size))
    .h(px(size))
    .flex_none()
}

pub fn icon_paths(name: &str, color_hex: &str) -> String {
    let inner = match name {
        "brand" => r#"<path d="M5 7l3.2 10L12 4l3.8 13L19 7" stroke-width="2.4"/>"#,
        "board" => {
            r#"<rect x="3" y="4" width="5" height="16" rx="1.5"/><rect x="10" y="4" width="5" height="12" rx="1.5"/><rect x="17" y="4" width="4" height="8" rx="1.5"/>"#
        }
        "pool" => {
            r#"<path d="M12 3l9 5-9 5-9-5 9-5z"/><path d="M3 13l9 5 9-5"/><path d="M3 17l9 5 9-5"/>"#
        }
        "mr" => {
            r#"<circle cx="6" cy="6" r="2.5"/><circle cx="6" cy="18" r="2.5"/><circle cx="18" cy="6" r="2.5"/><path d="M6 8.5v7M18 8.5v3a3 3 0 0 1-3 3H8.5"/>"#
        }
        "code" => r#"<path d="M8 7l-5 5 5 5M16 7l5 5-5 5M13.5 4l-3 16"/>"#,
        "workflow" => {
            r#"<circle cx="6" cy="5" r="2.3"/><circle cx="18" cy="5" r="2.3"/><circle cx="12" cy="19" r="2.3"/><path d="M7.3 6.8l3.4 10M16.7 6.8l-3.4 10M8.5 5h7"/>"#
        }
        "settings" => {
            r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/>"#
        }
        "sidebar" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M9 4v16"/>"#,
        "plus" => r#"<path d="M12 5v14M5 12h14"/>"#,
        "palette" => {
            r#"<rect x="3" y="3" width="7" height="7" rx="2"/><rect x="14" y="3" width="7" height="7" rx="2"/><rect x="3" y="14" width="7" height="7" rx="2"/><circle cx="17.5" cy="17.5" r="3.5"/>"#
        }
        "search" => r#"<circle cx="11" cy="11" r="7"/><path d="M20 20l-3.5-3.5"/>"#,
        "window" => {
            r#"<rect x="4" y="4" width="16" height="16" rx="3"/><path d="M14 10l6-6M15 4h5v5"/>"#
        }
        "shield" => {
            r#"<path d="M12 3l8 3v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V6l8-3z"/><path d="M9 12l2 2 4-4"/>"#
        }
        "terminal" => {
            r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M7 9l3 3-3 3M13 15h4"/>"#
        }
        "gate" => r#"<path d="M12 3l8 9-8 9-8-9 8-9z"/>"#,
        _ => r#"<circle cx="12" cy="12" r="8"/>"#,
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="{color_hex}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">{inner}</svg>"#
    )
}

pub fn status_pill_dynamic(status_fn: impl Fn() -> String + 'static) -> View {
    let sf = std::rc::Rc::new(status_fn);
    let sf_bg = sf.clone();
    let sf_bd = sf.clone();
    let sf_txt = sf.clone();
    let sf_col = sf.clone();
    let sf_dot = sf.clone();
    view()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .px(px(8.0))
        .py(px(2.5))
        .rounded_full()
        .bg(move || t::tone_bg(crate::types::status_tone(&sf_bg())))
        .border(px(1.0))
        .border_color(move || t::tone_color(crate::types::status_tone(&sf_bd())).opacity(0.22))
        .flex_none()
        .transition_colors()
        .duration(180.0)
        .child(
            view()
                .size(px(5.5))
                .rounded_full()
                .bg(move || t::tone_color(crate::types::status_tone(&sf_dot())))
                .flex_none(),
        )
        .child(
            text(move || SharedString::from(crate::types::status_label_zh(&sf_txt())))
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || t::tone_color(crate::types::status_tone(&sf_col())))
                .number_of_lines(1),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_pointer_target_meets_wcag_24px_floor() {
        assert_eq!(MIN_POINTER_TARGET_PX, 24.0);
        const {
            assert!(MIN_POINTER_TARGET_PX >= 24.0);
        }
    }

    #[test]
    fn notice_tone_prefix_maps_known_and_unknown_tones() {
        assert_eq!(notice_tone_prefix("ok"), "✓ 成功");
        assert_eq!(notice_tone_prefix("warn"), "! 警告");
        assert_eq!(notice_tone_prefix("bad"), "× 错误");
        assert_eq!(notice_tone_prefix("info"), "i 提示");
        assert_eq!(notice_tone_prefix("accent"), "i 提示");
        assert_eq!(notice_tone_prefix("cyan"), "i 提示");
        assert_eq!(notice_tone_prefix(""), "i 提示");
        assert_eq!(notice_tone_prefix("unknown-tone"), "i 提示");
    }
}
