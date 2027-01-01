use crate::primitives::{BtnKind, card, heading_level, icon_button, icon_glyph, text_label};
use crate::tokens as t;
use nsh_core::prelude::*;
use std::sync::Arc;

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
                    .py(px(16.0))
                    .px(px(16.0))
                    .child(
                        view()
                            .absolute()
                            .inset(px(0.0))
                            .w_full()
                            .h_full()
                            .bg(t::modal_scrim())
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
                            .rounded(px(t::radii::MODAL))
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
        .py(px(t::spacing::XL))
        .border_b(px(1.0))
        .border_color(t::hairline())
        .child(
            view()
                .flex_col()
                .gap(px(3.0))
                .child(heading_level(title.to_string(), t::typography::SIZE_XL, 1))
                .when(!subtitle.is_empty(), |v| {
                    v.child(text_label(
                        subtitle.to_string(),
                        t::typography::SIZE_MD,
                        t::text_muted(),
                    ))
                }),
        )
        .child(icon_button(
            Some(icon_glyph("✕", t::text_sec(), t::typography::SIZE_MD).into_element()),
            "关闭",
            close_label,
            BtnKind::Ghost,
            test_id,
            close,
        ))
}
