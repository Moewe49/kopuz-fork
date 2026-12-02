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

/// Inline style for the Android off-canvas drawer. A collapsed drawer used to
/// be `width: 0` while still carrying `border-r`: borders are not part of the
/// content width, so a 1px full-height line stayed painted on the left screen
/// edge. `visibility: hidden` removes the whole box (border included) and, as
/// it is discrete, flips only at the end of the width transition so the close
/// animation still plays.
pub fn android_drawer_style(collapsed: bool, extra: &str) -> String {
    let (width, visibility) = if collapsed {
        ("0px", "hidden")
    } else {
        ("280px", "visible")
    };
    format!(
        "position: fixed; left: 0; top: 0; z-index: 100; height: 100%; width: {width}; visibility: {visibility};{extra}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapsed_drawer_is_hidden_not_just_zero_width() {
        let s = android_drawer_style(true, "");
        assert!(s.contains("width: 0px"));
        assert!(s.contains("visibility: hidden"));
    }

    #[test]
    fn open_drawer_is_visible() {
        let s = android_drawer_style(false, " background: red;");
        assert!(s.contains("width: 280px"));
        assert!(s.contains("visibility: visible"));
        assert!(s.ends_with("background: red;"));
    }
}
