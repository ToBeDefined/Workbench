use crate::primitives::{BtnKind, card, heading_level, icon_button, icon_glyph, text_label};
use crate::tokens as t;
use nsh_core::prelude::*;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq)]
struct ModalDialogDefaults {
    close_on_escape: bool,
    auto_focus: bool,
    overlay_z_index: i32,
    card_z_index: i32,
    padding_px: f32,
}

fn modal_dialog_defaults() -> ModalDialogDefaults {
    ModalDialogDefaults {
        close_on_escape: false,
        auto_focus: true,
        overlay_z_index: 2000,
        card_z_index: 1,
        padding_px: 16.0,
    }
}

fn modal_backdrop_test_id(test_id: &str) -> String {
    format!("{test_id}-backdrop")
}

fn modal_has_subtitle(subtitle: &str) -> bool {
    !subtitle.is_empty()
}

fn modal_close_a11y_label(title: &str) -> String {
    format!("关闭 {}", title)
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
    let backdrop_tid = modal_backdrop_test_id(test_id);
    let defaults = modal_dialog_defaults();
    when(open, move || {
        let body = body.clone();
        let on_dismiss = on_dismiss.clone();
        let m = motion().entering(MotionPreset::ZoomIn);
        nsh_base::dialog()
            .close_on_escape(defaults.close_on_escape)
            .auto_focus(defaults.auto_focus)
            .child(
                view()
                    .absolute()
                    .inset(px(0.0))
                    .w_full()
                    .h_full()
                    .z_index(defaults.overlay_z_index)
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .py(px(defaults.padding_px))
                    .px(px(defaults.padding_px))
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
                            .z_index(defaults.card_z_index)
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
    let close_label = modal_close_a11y_label(title);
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
                .when(modal_has_subtitle(subtitle), |v| {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modal_backdrop_test_id_appends_backdrop_suffix() {
        assert_eq!(
            modal_backdrop_test_id("settings-modal"),
            "settings-modal-backdrop"
        );
        assert_eq!(modal_backdrop_test_id(""), "-backdrop");
    }

    #[test]
    fn modal_dialog_defaults_disable_escape_and_enable_auto_focus() {
        let defaults = modal_dialog_defaults();
        assert!(!defaults.close_on_escape);
        assert!(defaults.auto_focus);
        assert_eq!(defaults.overlay_z_index, 2000);
        assert_eq!(defaults.card_z_index, 1);
        assert_eq!(defaults.padding_px, 16.0);
    }

    #[test]
    fn modal_has_subtitle_only_when_non_empty() {
        assert!(!modal_has_subtitle(""));
        assert!(modal_has_subtitle("Configure workspace runtime"));
    }

    #[test]
    fn modal_close_a11y_label_formats_chinese_close_prefix_with_title() {
        assert_eq!(modal_close_a11y_label("新建任务"), "关闭 新建任务");
        assert_eq!(modal_close_a11y_label("Settings"), "关闭 Settings");
    }
}
