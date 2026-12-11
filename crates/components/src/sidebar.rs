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

/// Whether the sidebar entry for `item` is highlighted while `current` is shown.
/// A podcast's / audiobook's detail page keeps its overview entry highlighted.
pub fn route_is_active(current: Route, item: Route) -> bool {
    current == item
        || (item == Route::Podcasts && current == Route::Podcast)
        || (item == Route::Audiobooks && current == Route::Audiobook)
}

/// Inline style for the Android off-canvas drawer.
///
/// The drawer slides with `transform`, at a fixed width. It used to animate
/// `width` from 0 to 280px, which re-laid-out the drawer and everything in it
/// on every frame of the 300ms transition; a transform runs on the compositor
/// without layout or paint.
///
/// `visibility: hidden` removes the collapsed box entirely (no 1px border left
/// on the screen edge, no hit-testing) and, being discrete, flips only at the
/// end of the transition so the close animation still plays.
pub fn android_drawer_style(collapsed: bool, extra: &str) -> String {
    let (transform, visibility) = if collapsed {
        ("translateX(-100%)", "hidden")
    } else {
        ("translateX(0)", "visible")
    };
    format!(
        "position: fixed; left: 0; top: 0; z-index: 100; height: 100%; width: 280px; \
         transform: {transform}; visibility: {visibility}; will-change: transform;{extra}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn podcast_detail_highlights_podcasts_entry() {
        assert!(route_is_active(Route::Podcast, Route::Podcasts));
        assert!(route_is_active(Route::Podcasts, Route::Podcasts));
        assert!(!route_is_active(Route::Podcasts, Route::Radio));
        assert!(!route_is_active(Route::Podcast, Route::Radio));
    }

    #[test]
    fn audiobook_detail_highlights_audiobooks_entry() {
        assert!(route_is_active(Route::Audiobook, Route::Audiobooks));
        assert!(route_is_active(Route::Audiobooks, Route::Audiobooks));
        assert!(!route_is_active(Route::Audiobook, Route::Podcasts));
        assert!(!route_is_active(Route::Podcast, Route::Audiobooks));
    }

    #[test]
    fn collapsed_drawer_is_hidden_not_just_zero_width() {
        let s = android_drawer_style(true, "");
        assert!(s.contains("translateX(-100%)"));
        assert!(s.contains("visibility: hidden"));
    }

    #[test]
    fn open_drawer_is_visible() {
        let s = android_drawer_style(false, " background: red;");
        assert!(s.contains("translateX(0)"));
        assert!(s.contains("width: 280px"));
        assert!(s.contains("visibility: visible"));
        assert!(s.ends_with("background: red;"));
    }
}
