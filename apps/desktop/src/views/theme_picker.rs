use crate::state::Store;
use crate::theme as t;
use crate::ui_kit as k;
use nsh_core::prelude::*;

pub fn theme_modal(st: Store) -> AnyElement {
    let st_dismiss = st.clone();
    let st_close = st.clone();
    k::modal_card(
        st.theme_modal_open,
        "modal-theme",
        780.0,
        880.0,
        move || st_dismiss.theme_modal_open.set(false),
        move || {
            let st_c = st_close.clone();
            let st_list = st_close.clone();
            let st_cur_lbl = st_close.clone();
            view()
                .flex_col()
                .w_full()
                .child(k::modal_header(
                    "主题色设计",
                    "四套完整色板共享「琥珀金 = 门禁待裁决」语义；主行动色可换，拍板直觉不变",
                    move || {
                        st_c.theme_modal_open.set(false);
                    },
                    "btn-close-theme",
                ))
                .child(
                    view().px(px(18.0)).pt(px(12.0)).child(
                        text(move || {
                            let tid = st_cur_lbl.theme_id.get();
                            let name = t::palette_by_id(&tid).map(|p| p.name).unwrap_or("冰川青蓝");
                            k::sh(format!("当前主题：{name}"))
                        })
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t::accent_soft()),
                    ),
                )
                .child(
                    view()
                        .px(px(16.0))
                        .pt(px(10.0))
                        .pb(px(16.0))
                        .h(px(590.0))
                        .child(
                            scroll()
                                .w_full()
                                .h_full()
                                .child(theme_picker_list(st_list, true)),
                        ),
                )
                .into_element()
        },
    )
}

pub fn theme_picker_list(st: Store, close_on_select: bool) -> View {
    let mut col = view().flex_col().gap(px(9.0)).w_full();

    col = col.child(group_header("白肤 · 浅色皮肤（清爽纸感，3 款）"));
    for p in t::palettes().iter().filter(|p| p.is_light) {
        col = col.child(preset_row(st.clone(), *p, close_on_select).into_element());
    }

    col = col.child(
        view()
            .pt(px(8.0))
            .child(group_header("暗肤 · 深色皮肤（沉浸低刺激，4 款）")),
    );
    for p in t::palettes().iter().filter(|p| !p.is_light) {
        col = col.child(preset_row(st.clone(), *p, close_on_select).into_element());
    }

    col
}

fn group_header(label: &str) -> View {
    view().px(px(2.0)).pt(px(2.0)).pb(px(2.0)).child(
        text(label.to_string())
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t::text_sec()),
    )
}

fn mini_preview(p: &t::Palette) -> View {
    view()
        .w(px(122.0))
        .h(px(74.0))
        .rounded(px(9.0))
        .overflow_hidden()
        .border(px(1.0))
        .border_color(t::ac(p.border))
        .bg(t::ac(p.bg_side))
        .flex_row()
        .flex_none()
        .child(
            view()
                .w(px(30.0))
                .h_full()
                .bg(t::ac(p.bg_side))
                .p(px(5.0))
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .w(px(16.0))
                        .h(px(3.0))
                        .rounded(px(2.0))
                        .bg(t::ac(p.accent)),
                )
                .child(
                    view()
                        .w(px(19.0))
                        .h(px(3.0))
                        .rounded(px(2.0))
                        .bg(t::ac(p.text_muted))
                        .opacity(0.5),
                )
                .child(
                    view()
                        .w(px(17.0))
                        .h(px(3.0))
                        .rounded(px(2.0))
                        .bg(t::ac(p.text_muted))
                        .opacity(0.35),
                ),
        )
        .child(
            view()
                .flex_1()
                .h_full()
                .bg(t::ac(p.bg))
                .p(px(6.0))
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .child(
                            view()
                                .w(px(34.0))
                                .h(px(4.0))
                                .rounded(px(2.0))
                                .bg(t::ac(p.text)),
                        )
                        .child(
                            view()
                                .w(px(14.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(t::ac(p.ok).opacity(0.4)),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .child(view().size(px(6.0)).rounded_full().bg(t::ac(p.ok)))
                        .child(view().w(px(8.0)).h(px(1.5)).bg(t::ac(p.ok)))
                        .child(view().size(px(6.0)).rounded_full().bg(t::ac(p.warn))),
                )
                .child(
                    view()
                        .w_full()
                        .rounded(px(4.0))
                        .bg(t::ac(p.gate_bg))
                        .border(px(1.0))
                        .border_color(t::ac(p.warn).opacity(0.4))
                        .px(px(4.0))
                        .py(px(3.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(view().size(px(4.0)).rounded_full().bg(t::ac(p.warn)))
                        .child(
                            view()
                                .w(px(20.0))
                                .h(px(7.0))
                                .rounded(px(2.5))
                                .bg(t::ac(p.accent)),
                        ),
                ),
        )
}

fn preset_row(st: Store, p: t::Palette, close_on_select: bool) -> nsh_base::ButtonElement {
    let pid_press = p.id.to_string();
    let pid_bg = p.id.to_string();
    let st_press = st.clone();
    let st_bg_c = st.clone();
    let st_active_txt = st.clone();
    let pid_txt = p.id.to_string();
    let st_active_bd = st.clone();
    let pid_bd = p.id.to_string();

    let st_sel = st.clone();
    let pid_sel = p.id.to_string();
    let row = k::interactive_row(&format!("theme-preset-{}", p.id), move || {
        st_press.set_theme_preset(&pid_press);
        if close_on_select {
            st_press.theme_modal_open.set(false);
        }
    })
    .w_full()
    .flex_row()
    .items_center()
    .gap(px(14.0))
    .p(px(12.0))
    .rounded(px(12.0))
    .border(px(1.0))
    .transition_all()
    .duration(160.0)
    .selected(move || st_active_bg_id(&st_sel, &pid_sel))
    .bg(move || {
        if st_active_bg_id(&st_bg_c, &pid_bg) {
            t::accent_tint(0.12)
        } else {
            t::bg()
        }
    })
    .border_color(move || {
        if st_active_bg_id(&st_active_bd, &pid_bd) {
            t::accent().opacity(0.55)
        } else {
            t::hairline()
        }
    })
    .hover(|s| s.border_color(t::accent().opacity(0.4)))
    .child(mini_preview(&p))
        .child(
            view()
                .flex_1()
                .flex_col()
                .gap(px(4.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(k::heading(p.name.to_string(), 14.0))
                        .child(k::text_label(p.tagline.to_string(), 11.0, t::text_muted())),
                )
                .child(k::text_label(p.desc.to_string(), 11.5, t::text_sec()))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(swatch_dot(p.accent))
                        .child(swatch_dot(p.accent_soft))
                        .child(swatch_dot(p.ok))
                        .child(swatch_dot(p.warn))
                        .child(swatch_dot(p.bad))
                        .child(view().ml(px(4.0)).child(k::mono_label(
                            format!("#{:06X}", p.accent),
                            10.0,
                            t::text_muted(),
                        ))),
                ),
        )
        .child(when(
            move || st_active_txt.theme_id.get() == pid_txt,
            move || k::pill("使用中", "ok").into_element(),
        ));

    row
}

fn st_active_bg_id(st: &Store, pid: &str) -> bool {
    st.theme_id.get() == pid
}

fn swatch_dot(hex: u32) -> View {
    view()
        .w(px(14.0))
        .h(px(14.0))
        .rounded_full()
        .bg(t::ac(hex))
        .border(px(1.0))
        .border_color(t::hairline())
        .flex_none()
}
