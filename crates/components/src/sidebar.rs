use dioxus::prelude::*;
use kopuz_route::Route;

#[derive(Props, Clone, PartialEq)]
pub struct SidebarProps {
    pub current_route: Signal<Route>,
    pub on_navigate: EventHandler<Route>,
    #[props(default)]
    pub on_select_playlist: EventHandler<String>,
}

#[derive(Clone, Copy)]
pub struct SidebarCollapsed(pub Signal<bool>);

#[component]
pub fn Sidebar(props: SidebarProps) -> Element {
    let config = use_context::<Signal<config::AppConfig>>();
    // Memo so the always-mounted sidebar doesn't re-render on every config
    // write — only when the UI style actually changes.
    let ui_style = use_memo(move || config.read().ui_style);
    match *ui_style.read() {
        config::UiStyle::Modern => rsx! {
            crate::modern::sidebar::SidebarModern {
                current_route: props.current_route,
                on_navigate: props.on_navigate,
                on_select_playlist: props.on_select_playlist,
            }
        },
        config::UiStyle::Normal => rsx! {
            crate::normal::sidebar::SidebarNormal {
                current_route: props.current_route,
                on_navigate: props.on_navigate,
                on_select_playlist: props.on_select_playlist,
            }
        },
    }
}
