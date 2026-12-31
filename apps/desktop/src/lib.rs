pub mod config;
pub mod display;
pub mod dpop;
pub mod notify;
pub mod pty;
pub mod rpc;
pub mod state;
pub mod store_logic;
pub mod studio_model;
pub mod theme;
pub mod timeline;
pub mod types;
pub mod ui_copy;
pub mod ui_kit;
pub mod views;

use nsh_core::desktop::{TitleBarOptions, TitleBarStyle, WindowAttributes};
use nsh_core::element::desktop::window as app_window;
use nsh_core::prelude::*;
use state::{Store, default_local_socket};
use views::shell::app_shell;

#[native_module("app/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

#[component]
pub fn App() -> impl IntoElement {
    theme::init_from_storage();
    theme::apply_active_theme();
    let st = Store::new(default_local_socket());
    if st.launch_cwd.get().is_empty() {
        let initial_cwd = st
            .most_recent_valid_repo()
            .unwrap_or_else(|| std::env::var("HOME").unwrap_or_default());
        st.launch_cwd.set(initial_cwd);
    }
    st.start_engine_loops();

    let mut tb = TitleBarOptions::default();
    tb.style = TitleBarStyle::Hidden;
    tb.height = Some(px(46.0));
    let mut wa = WindowAttributes::default();
    wa.title_bar = Some(tb);

    app_window().id("main").attributes(wa).content(move || {
        let st_for_shell = st.clone();
        let st_for_epoch = st.clone();
        view().w_full().h_full().child(each(
            move || vec![st_for_epoch.theme_epoch.get()],
            |e: &u64| e.to_string(),
            move |_e: ReadSignal<u64>, _i: ReadSignal<usize>| -> AnyElement {
                let st_app = st_for_shell.clone();
                app_shell(st_app).into_element()
            },
        ))
    })
}
