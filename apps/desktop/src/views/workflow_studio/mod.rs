mod canvas;
mod diagnostics;
mod inspector;
mod palette;
mod toolbar;

pub use canvas::StudioCardItem;

use crate::state::Store;
use crate::ui_kit::Paint;
use nsh_core::prelude::*;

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
        .bg(Paint::Canvas.color())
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
