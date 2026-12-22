use config::{AppConfig, MusicService};
use dioxus::prelude::*;
use kopuz_route::Route;

/// One entry of the navigation, shared by both UI styles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavItem {
    /// Stable id, saved in `AppConfig::sidebar_order`.
    pub key: &'static str,
    /// Locale key of the text.
    pub label: &'static str,
    pub route: Route,
    pub icon: &'static str,
}

const fn item(
    key: &'static str,
    label: &'static str,
    route: Route,
    icon: &'static str,
) -> NavItem {
    NavItem {
        key,
        label,
        route,
        icon,
    }
}

/// Finding something new to play.
const EXPLORE: &[NavItem] = &[
    item("home", "home", Route::Home, "fa-solid fa-house"),
    item(
        "search",
        "search",
        Route::Search,
        "fa-solid fa-magnifying-glass",
    ),
    item(
        "discover",
        "discover",
        Route::Discover,
        "fa-solid fa-compass",
    ),
];

/// What the user already has.
const LIBRARY: &[NavItem] = &[
    item("library", "tracks", Route::Library, "fa-solid fa-music"),
    item(
        "favorites",
        "favorites",
        Route::Favorites,
        "fa-solid fa-heart",
    ),
    item(
        "albums",
        "albums",
        Route::Album,
        "fa-solid fa-record-vinyl",
    ),
    item("artists", "artists", Route::Artist, "fa-solid fa-user"),
    item(
        "playlists",
        "playlists",
        Route::Playlists,
        "fa-solid fa-list",
    ),
    item(
        "podcasts-title",
        "podcasts-title",
        Route::Podcasts,
        "fa-solid fa-podcast",
    ),
    item(
        "audiobooks-title",
        "audiobooks-title",
        Route::Audiobooks,
        "fa-solid fa-book-open",
    ),
];

/// Pinned to the bottom, always reachable without scrolling.
const TOOLS: &[NavItem] = &[
    #[cfg(all(
        not(target_arch = "wasm32"),
        not(target_os = "android"),
        not(target_os = "ios")
    ))]
    item("ytdlp", "ytdlp", Route::Ytdlp, "fa-solid fa-download"),
    item(
        "activity",
        "activity",
        Route::Activity,
        "fa-solid fa-chart-simple",
    ),
    item(
        "settings",
        "settings",
        Route::Settings,
        "fa-solid fa-gear",
    ),
];

/// A group of the scrolling part, with its entries in the user's order.
#[derive(Debug, Clone, PartialEq)]
pub struct NavSection {
    /// Locale key of the heading; the first group needs none.
    pub title: Option<&'static str>,
    pub items: Vec<NavItem>,
}

/// The scrolling part of the navigation. The user's order applies within a group, an
/// entry never leaves its group.
pub fn nav_sections(config: &AppConfig) -> Vec<NavSection> {
    // Discover is a YouTube Music page; elsewhere it could only say so.
    let discover = config
        .server
        .as_ref()
        .is_some_and(|s| s.service == MusicService::YtMusic);
    let ordered = |items: &[NavItem]| {
        let mut items: Vec<NavItem> = items
            .iter()
            .filter(|i| discover || i.route != Route::Discover)
            .copied()
            .collect();
        // Stable: entries the saved order does not know keep their place at the end.
        items.sort_by_key(|i| {
            config
                .sidebar_order
                .iter()
                .position(|k| k == i.key)
                .unwrap_or(usize::MAX)
        });
        items
    };
    vec![
        NavSection {
            title: None,
            items: ordered(EXPLORE),
        },
        NavSection {
            title: Some("library"),
            items: ordered(LIBRARY),
        },
    ]
}

pub fn nav_tools() -> &'static [NavItem] {
    TOOLS
}

/// The saved order after `key` traded places with `other`, its neighbour in the group.
pub fn swapped_order(order: &[String], key: &str, other: &str) -> Vec<String> {
    let mut order = order.to_vec();
    for k in [key, other] {
        if !order.iter().any(|o| o == k) {
            order.push(k.to_string());
        }
    }
    let at = |k: &str| order.iter().position(|o| o == k);
    if let (Some(a), Some(b)) = (at(key), at(other)) {
        order.swap(a, b);
    }
    order
}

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

    fn config_with(service: Option<MusicService>, order: &[&str]) -> AppConfig {
        let mut config = AppConfig::default();
        config.server = service.map(|s| {
            config::MusicServer::new_with_service("test".into(), "http://localhost".into(), s)
        });
        config.sidebar_order = order.iter().map(|k| k.to_string()).collect();
        config
    }

    fn keys(section: &NavSection) -> Vec<&'static str> {
        section.items.iter().map(|i| i.key).collect()
    }

    #[test]
    fn saved_order_applies_within_a_group_only() {
        // "albums" is saved before "home", but stays in the library group.
        let config = config_with(None, &["albums", "search", "home", "library"]);
        let sections = nav_sections(&config);
        assert_eq!(keys(&sections[0]), ["search", "home"]);
        assert_eq!(keys(&sections[1])[..3], ["albums", "library", "favorites"]);
    }

    #[test]
    fn discover_needs_youtube_music() {
        let has = |service| {
            keys(&nav_sections(&config_with(service, &[]))[0]).contains(&"discover")
        };
        assert!(has(Some(MusicService::YtMusic)));
        assert!(!has(Some(MusicService::Jellyfin)));
        assert!(!has(None));
    }

    #[test]
    fn every_entry_is_known_to_the_saved_order() {
        // Otherwise the migration on load would drop its position again.
        let known = config::default_sidebar_order();
        for i in EXPLORE.iter().chain(LIBRARY) {
            assert!(known.iter().any(|k| k == i.key), "{}", i.key);
        }
    }

    #[test]
    fn moving_trades_places_even_with_foreign_keys_between() {
        let order: Vec<String> = ["library", "home", "albums"].map(String::from).to_vec();
        assert_eq!(
            swapped_order(&order, "albums", "library"),
            ["albums", "home", "library"]
        );
        // Neither known yet: both are added, in their new order.
        assert_eq!(swapped_order(&[], "b", "a"), ["a", "b"]);
    }

    #[test]
    fn podcast_detail_highlights_podcasts_entry() {
        assert!(route_is_active(Route::Podcast, Route::Podcasts));
        assert!(route_is_active(Route::Podcasts, Route::Podcasts));
        assert!(!route_is_active(Route::Podcasts, Route::Library));
        assert!(!route_is_active(Route::Podcast, Route::Library));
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
