pub mod dpop;
pub mod pty;
pub mod rpc;
pub mod state;
pub mod store_logic;
pub mod theme;
pub mod timeline;
pub mod types;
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
    theme::apply_dark_theme();
    let st = Store::new(default_local_socket());
    if st.launch_cwd.get().is_empty() {
        st.launch_cwd.set(std::env::var("HOME").unwrap_or_default());
    }
    st.start_engine_loops();

    let mut tb = TitleBarOptions::default();
    tb.style = TitleBarStyle::Hidden;
    tb.height = Some(px(46.0));
    let mut wa = WindowAttributes::default();
    wa.title_bar = Some(tb);

    app_window()
        .id("main")
        .attributes(wa)
        .content(move || app_shell(st.clone()))
}
