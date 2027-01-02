use crate::state::{DesktopIntent, Store};
use crate::theme as t;
use crate::ui_kit as k;
use crate::ui_kit::{Metric, Paint};
use nsh_core::prelude::*;

pub fn theme_modal(st: Store) -> AnyElement {
    let st_dismiss = st.clone();
    let st_close = st.clone();
    k::modal_card(
        st.theme_modal_open(),
        "modal-theme",
        780.0,
        620.0,
        move || st_dismiss.dispatch(DesktopIntent::CloseThemeModal),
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
                        st_c.dispatch(DesktopIntent::CloseThemeModal);
                    },
                    "btn-close-theme",
                ))
                .child(
                    view()
                        .px(Metric::InsetBlock.points())
                        .pt(k::Space::Lg.to_points())
                        .child(
                            text(move || {
                                let tid = st_cur_lbl.theme_id().get();
                                let name =
                                    t::palette_by_id(&tid).map(|p| p.name).unwrap_or("冰川青蓝");
                                k::sh(format!("当前主题：{name}"))
                            })
                            .text_size(Metric::TypeLabel.points())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Paint::ActionSurface.color()),
                        ),
                )
                .child(
                    view()
                        .px(k::Space::Xl.to_points())
                        .pt(Metric::InsetField.points())
                        .pb(k::Space::Xl.to_points())
                        .h(px(480.0))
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
    let mut col = view()
        .flex_col()
        .gap(Metric::InsetRelaxed.points())
        .w_full();

    col = col.child(group_header("白肤 · 浅色皮肤（清爽纸感，3 款）"));
    for p in t::palettes().iter().filter(|p| p.is_light) {
        col = col.child(preset_row(st.clone(), *p, close_on_select).into_element());
    }

    col = col.child(
        view()
            .pt(k::Space::Md.to_points())
            .child(group_header("暗肤 · 深色皮肤（沉浸低刺激，4 款）")),
    );
    for p in t::palettes().iter().filter(|p| !p.is_light) {
        col = col.child(preset_row(st.clone(), *p, close_on_select).into_element());
    }

    col
}

fn group_header(label: &str) -> View {
    view()
        .px(k::Space::Xxs.to_points())
        .pt(k::Space::Xxs.to_points())
        .pb(k::Space::Xxs.to_points())
        .child(
            text(label.to_string())
                .text_size(Metric::TypeLabel.points())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(Paint::Secondary.color()),
        )
}

fn mini_preview(p: &t::Palette) -> View {
    view()
        .w(px(122.0))
        .h(px(74.0))
        .rounded(Metric::CornerInput.points())
        .overflow_hidden()
        .border(Metric::StrokeOutline.points())
        .border_color(t::ac(p.border))
        .bg(t::ac(p.bg_side))
        .flex_row()
        .flex_none()
        .child(
            view()
                .w(Metric::InsetHero.points())
                .h_full()
                .bg(t::ac(p.bg_side))
                .p(Metric::InsetDense.points())
                .flex_col()
                .gap(k::Space::Xs.to_points())
                .child(
                    view()
                        .w(Metric::WidthAction.points())
                        .h(Metric::InsetCompact.points())
                        .rounded(Metric::StrokeFocus.points())
                        .bg(t::ac(p.accent)),
                )
                .child(
                    view()
                        .w(px(19.0))
                        .h(Metric::InsetCompact.points())
                        .rounded(Metric::StrokeFocus.points())
                        .bg(t::ac(p.text_muted))
                        .opacity(0.5),
                )
                .child(
                    view()
                        .w(px(17.0))
                        .h(Metric::InsetCompact.points())
                        .rounded(Metric::StrokeFocus.points())
                        .bg(t::ac(p.text_muted))
                        .opacity(0.35),
                ),
        )
        .child(
            view()
                .flex_1()
                .h_full()
                .bg(t::ac(p.bg))
                .p(k::Space::Sm.to_points())
                .flex_col()
                .gap(k::Space::Xs.to_points())
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(Metric::InsetCompact.points())
                        .child(
                            view()
                                .w(px(34.0))
                                .h(k::Space::Xs.to_points())
                                .rounded(Metric::StrokeFocus.points())
                                .bg(t::ac(p.text)),
                        )
                        .child(
                            view()
                                .w(Metric::WidthIcon.points())
                                .h(k::Space::Sm.to_points())
                                .rounded_full()
                                .bg(t::ac(p.ok).opacity(0.4)),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(Metric::InsetCompact.points())
                        .child(
                            view()
                                .size(k::Space::Sm.to_points())
                                .rounded_full()
                                .bg(t::ac(p.ok)),
                        )
                        .child(
                            view()
                                .w(k::Space::Md.to_points())
                                .h(Metric::InsetTight.points())
                                .bg(t::ac(p.ok)),
                        )
                        .child(
                            view()
                                .size(k::Space::Sm.to_points())
                                .rounded_full()
                                .bg(t::ac(p.warn)),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .rounded(Metric::CornerSmall.points())
                        .bg(t::ac(p.gate_bg))
                        .border(Metric::StrokeOutline.points())
                        .border_color(t::ac(p.warn).opacity(0.4))
                        .px(k::Space::Xs.to_points())
                        .py(Metric::InsetCompact.points())
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            view()
                                .size(k::Space::Xs.to_points())
                                .rounded_full()
                                .bg(t::ac(p.warn)),
                        )
                        .child(
                            view()
                                .w(k::Space::Xxl.to_points())
                                .h(Metric::InsetRowPlus.points())
                                .rounded(Metric::InsetBadge.points())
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
    k::interactive_row(&format!("theme-preset-{}", p.id), move || {
        st_press.set_theme_preset(&pid_press);
        if close_on_select {
            st_press.dispatch(DesktopIntent::CloseThemeModal);
        }
    })
    .w_full()
    .flex_row()
    .items_center()
    .gap(Metric::InsetSection.points())
    .p(k::Space::Lg.to_points())
    .rounded(Metric::CornerCard.points())
    .border(Metric::StrokeOutline.points())
    .transition_all()
    .duration(160.0)
    .selected(move || st_active_bg_id(&st_sel, &pid_sel))
    .bg(move || {
        if st_active_bg_id(&st_bg_c, &pid_bg) {
            Paint::ActionTint.color()
        } else {
            t::bg()
        }
    })
    .border_color(move || {
        if st_active_bg_id(&st_active_bd, &pid_bd) {
            Paint::Action.color().opacity(0.55)
        } else {
            Paint::Divider.color()
        }
    })
    .hover(|s| s.border_color(Paint::Action.color().opacity(0.4)))
    .child(mini_preview(&p))
    .child(
        view()
            .flex_1()
            .flex_col()
            .gap(k::Space::Xs.to_points())
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(k::Space::Md.to_points())
                    .child(k::heading(p.name.to_string(), 14.0))
                    .child(k::text_label(
                        p.tagline.to_string(),
                        11.0,
                        Paint::Hint.color(),
                    )),
            )
            .child(k::text_label(
                p.desc.to_string(),
                11.5,
                Paint::Secondary.color(),
            ))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(Metric::InsetDense.points())
                    .child(swatch_dot(p.accent))
                    .child(swatch_dot(p.accent_soft))
                    .child(swatch_dot(p.ok))
                    .child(swatch_dot(p.warn))
                    .child(swatch_dot(p.bad))
                    .child(view().ml(k::Space::Xs.to_points()).child(k::mono_label(
                        format!("#{:06X}", p.accent),
                        10.0,
                        Paint::Hint.color(),
                    ))),
            ),
    )
    .child(when(
        move || st_active_txt.theme_id().get() == pid_txt,
        move || k::pill("使用中", "ok").into_element(),
    ))
}

fn st_active_bg_id(st: &Store, pid: &str) -> bool {
    st.theme_id().get() == pid
}

fn swatch_dot(hex: u32) -> View {
    view()
        .w(Metric::WidthIcon.points())
        .h(Metric::InsetSection.points())
        .rounded_full()
        .bg(t::ac(hex))
        .border(Metric::StrokeOutline.points())
        .border_color(Paint::Divider.color())
        .flex_none()
}
