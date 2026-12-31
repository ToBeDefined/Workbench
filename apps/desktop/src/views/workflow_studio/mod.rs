mod canvas;
mod diagnostics;
mod inspector;
mod palette;
mod toolbar;

pub use canvas::StudioCardItem;

use crate::state::Store;
use crate::theme as t;
use crate::ui_kit as k;
use nsh_core::prelude::*;

pub(crate) fn dyn_btn(
    label: impl IntoReactive<SharedString>,
    kind: k::BtnKind,
    test_id: &str,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let base_bg = match kind {
        k::BtnKind::Primary => t::accent(),
        k::BtnKind::Secondary => t::btn_sec(),
        k::BtnKind::Ghost => t::hover_tint(0.0),
        k::BtnKind::Danger => t::bad().opacity(0.10),
        k::BtnKind::Ok => t::ok().opacity(0.12),
    };
    let hover_bg = match kind {
        k::BtnKind::Primary => t::accent_hover(),
        k::BtnKind::Secondary => t::btn_sec_hover(),
        k::BtnKind::Ghost => t::hover_tint(0.065),
        k::BtnKind::Danger => t::bad().opacity(0.19),
        k::BtnKind::Ok => t::ok().opacity(0.20),
    };
    let fg = match kind {
        k::BtnKind::Primary => t::accent_ink(),
        k::BtnKind::Secondary => t::text(),
        k::BtnKind::Ghost => t::text_sec(),
        k::BtnKind::Danger => t::tone_color("bad"),
        k::BtnKind::Ok => t::tone_color("ok"),
    };
    let bd = match kind {
        k::BtnKind::Primary => t::primary_border(),
        k::BtnKind::Secondary => t::border(),
        k::BtnKind::Ghost => t::hover_tint(0.0),
        k::BtnKind::Danger => t::bad().opacity(0.25),
        k::BtnKind::Ok => t::ok().opacity(0.28),
    };
    k::interactive_row(test_id, on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(t::spacing::SM))
        .px(px(10.0))
        .py(px(5.5))
        .rounded(px(t::radii::CONTROL))
        .border_curve(BorderCurve::Continuous)
        .bg(base_bg)
        .border(px(1.0))
        .border_color(bd)
        .transition_all()
        .duration(150.0)
        .hover(move |s| s.bg(hover_bg))
        .active(|s| s.scale(0.98))
        .child(
            text(label)
                .text_size(px(t::typography::SIZE_SM))
                .font_weight(if matches!(kind, k::BtnKind::Primary) {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(fg)
                .number_of_lines(1),
        )
}

pub(crate) fn studio_input(
    value: Signal<String>,
    placeholder: &str,
    test_id: &str,
    multiline: bool,
    height: f32,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    nsh_base::input()
        .value(value)
        .placeholder(placeholder.to_string())
        .on_change(move |s: &str| on_change(s))
        .multiline(multiline)
        .w_full()
        .h(px(height))
        .px(px(10.0))
        .py(px(7.0))
        .bg(t::well())
        .text_color(t::text())
        .placeholder_color(t::hsla(t::current().text_muted))
        .caret_color(t::hsla(t::current().accent))
        .selection_color(t::hsla_op(t::current().accent, 0.28))
        .text_size(px(t::typography::SIZE_MD))
        .rounded(px(t::radii::CONTROL))
        .border(px(1.0))
        .border_color(t::border())
        .transition_all()
        .duration(140.0)
        .focus(|s| {
            s.border_color(t::focus_ring())
                .ring(px(t::FOCUS_RING_WIDTH_PX))
                .ring_color(t::focus_ring())
        })
        .test_id(test_id)
}

pub(crate) fn field_label(s: &str) -> Text {
    k::text_label(s.to_string(), 11.0, t::text_sec()).font_weight(FontWeight::MEDIUM)
}

pub(crate) fn section_title(s: &str) -> Text {
    k::heading(s.to_string(), t::typography::SIZE_MD)
}

pub(crate) fn format_min_sec(sec: u64) -> String {
    if sec >= 3600 {
        format!("{:.1}h", sec as f64 / 3600.0)
    } else if sec >= 60 {
        format!("{}m", sec / 60)
    } else {
        format!("{}s", sec)
    }
}

pub fn studio_root(st: Store) -> AnyElement {
    studio_root_in_window(st, "main")
}

pub fn studio_root_in_window(st: Store, window_id: &str) -> AnyElement {
    let win_banner = window_id.to_string();
    view()
        .flex_1()
        .w_full()
        .h_full()
        .flex_col()
        .bg(t::bg())
        .child(toolbar::studio_toolbar_in_window(st.clone(), window_id))
        .child(when(
            {
                let sig = st.wf_studio.banner;
                move || !sig.get().is_empty()
            },
            {
                let c = st.clone();
                move || toolbar::studio_banner(c.clone(), &win_banner).into_element()
            },
        ))
        .child(
            view()
                .flex_1()
                .w_full()
                .flex_row()
                .overflow_hidden()
                .child(palette::left_panel(st.clone(), window_id))
                .child(canvas::canvas_area(st.clone()))
                .child(inspector::right_inspector(st.clone(), window_id)),
        )
        .into_element()
}
