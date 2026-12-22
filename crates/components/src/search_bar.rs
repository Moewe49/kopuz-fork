use config::{AppConfig, MusicSource};
use dioxus::prelude::*;
use kopuz_route::Route;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;

/// Which platform the unified search bar queries. `Server` follows the
/// configured media server (YouTube Music / Jellyfin / Subsonic); `Local`
/// the on-disk library; `SoundCloud` the native SoundCloud search.
///
/// Lives in `config` because it is persisted: re-exported here so the rest of
/// the UI keeps referring to it as `search_bar::SearchSource`.
pub use config::SearchSource;

/// App-wide selected search source, driven by the dropdown in [`SearchBar`]
/// and read by the search page to decide which results view to render. The
/// authoritative value is `config.search_source`; this signal mirrors it so
/// components can react without every one of them writing config.
#[derive(Clone, Copy)]
pub struct SearchSourceState(pub Signal<SearchSource>);

/// Id of the search field, for the "go to search" shortcut.
const SEARCH_INPUT_ID: &str = "kopuz-search-input";

/// Puts the cursor into the search field and selects what is in it.
pub fn focus_search_input() {
    let _ = document::eval(&format!(
        "const el = document.getElementById('{SEARCH_INPUT_ID}'); if (el) {{ el.focus(); el.select(); }}"
    ));
}

/// Whether the search bar sits above `route`. Pages without anything to search for, or
/// with a search or URL field of their own, go without.
pub fn shows_search_bar(route: Route, mobile: bool) -> bool {
    match route {
        Route::Home | Route::Search | Route::Discover => true,
        // A phone screen has no room to spare on the other pages.
        Route::Library
        | Route::Album
        | Route::Artist
        | Route::Playlists
        | Route::Favorites
        | Route::Activity
        | Route::DiscoverPlaylist
        | Route::MixDetail => !mobile,
        _ => false,
    }
}

/// The app-wide search bar above the pages. Typing opens the results; it stays mounted
/// while that happens, so the cursor stays where it is.
#[component]
pub fn SearchBar(search_query: Signal<String>, current_route: Signal<Route>) -> Element {
    let debounce_gen = use_hook(|| Arc::new(AtomicU64::new(0)));
    let source_state = try_consume_context::<SearchSourceState>();
    let config = try_consume_context::<Signal<AppConfig>>();
    // The field is uncontrolled: writing the value back on each key press would drop
    // letters typed before the update reaches the page. When the query changes from
    // elsewhere (say, "search this artist"), a new key builds the field again with it.
    let mut own_query = use_signal(|| search_query.peek().clone());
    let mut field_epoch = use_signal(|| 0u32);
    let mut has_text = use_signal(|| !search_query.peek().is_empty());
    use_effect(move || {
        let query = search_query.read().clone();
        if *own_query.peek() != query {
            has_text.set(!query.is_empty());
            own_query.set(query);
            *field_epoch.write() += 1;
        }
    });

    let input_gen = debounce_gen.clone();
    let clear_gen = debounce_gen;
    let mobile = cfg!(target_os = "android");
    // In "system" title bar mode the profile button floats over the top right corner.
    let room_for_profile = config.is_some_and(|c| {
        !mobile && c.read().titlebar_mode == config::TitlebarMode::System
    });

    rsx! {
        div {
            class: if mobile { "shrink-0 flex items-center gap-2 px-3 py-2" } else { "shrink-0 flex items-center gap-2 px-8 pt-4 pb-1" },
            class: if room_for_profile { "pr-20" },
            div {
                class: "relative flex-1 max-w-2xl min-w-0",
                i { class: "fa-solid fa-magnifying-glass absolute left-4 top-1/2 -translate-y-1/2 text-slate-500 text-sm pointer-events-none" }
                // A list of one, because only list entries are rebuilt on a new key.
                for epoch in [field_epoch()] {
                    input {
                        key: "{epoch}",
                        id: SEARCH_INPUT_ID,
                        r#type: "text",
                        initial_value: "{own_query.peek()}",
                        placeholder: "{i18n::t(\"search_placeholder\")}",
                        "aria-label": i18n::t("search"),
                        class: "w-full bg-white/5 border border-white/10 rounded-full py-2 pl-11 pr-10 text-sm text-white focus:outline-none focus:border-white/25 focus:bg-white/10 transition-colors",
                        oninput: {
                            let debounce_gen = input_gen.clone();
                            move |evt: FormEvent| {
                                let value = evt.value();
                                if has_text() == value.is_empty() {
                                    has_text.set(!value.is_empty());
                                }
                                let tick = debounce_gen.fetch_add(1, Ordering::Relaxed) + 1;
                                let debounce_gen = debounce_gen.clone();
                                spawn(async move {
                                    utils::sleep(Duration::from_millis(150)).await;
                                    if debounce_gen.load(Ordering::Relaxed) != tick {
                                        return;
                                    }
                                    let open_results = !value.trim().is_empty();
                                    own_query.set(value.clone());
                                    search_query.set(value);
                                    if open_results && *current_route.peek() != Route::Search {
                                        current_route.set(Route::Search);
                                    }
                                });
                            }
                        },
                        onkeydown: move |e| {
                            e.stop_propagation();
                            // Back to results that are still in the field.
                            if e.key() == Key::Enter && *current_route.peek() != Route::Search {
                                current_route.set(Route::Search);
                            }
                        },
                    }
                }
                if has_text() {
                    button {
                        class: "absolute right-2 top-1/2 -translate-y-1/2 w-7 h-7 flex items-center justify-center rounded-full text-slate-500 hover:text-white transition-colors",
                        "aria-label": i18n::t("search_clear"),
                        title: i18n::t("search_clear"),
                        onclick: move |_| {
                            // Drops input that is still waiting for its delay.
                            clear_gen.fetch_add(1, Ordering::Relaxed);
                            has_text.set(false);
                            own_query.set(String::new());
                            search_query.set(String::new());
                            *field_epoch.write() += 1;
                        },
                        i { class: "fa-solid fa-xmark text-xs" }
                    }
                }
            }
            // Source dropdown — only when the context is wired and the config
            // is available for labels/availability.
            if let (Some(state), Some(config)) = (source_state, config) {
                SourceDropdown { source: state.0, config }
            }
        }
    }
}

#[component]
fn SourceDropdown(source: Signal<SearchSource>, config: Signal<AppConfig>) -> Element {
    let server_label = config
        .read()
        .server
        .as_ref()
        .map(|s| s.service.display_name().to_string());
    let soundcloud_ok = server::soundcloud::is_available();
    let current = *source.read();

    let value_str = match current {
        SearchSource::Local => "local",
        SearchSource::Server => "server",
        SearchSource::SoundCloud => "soundcloud",
    };

    rsx! {
        div {
            class: "relative shrink-0",
            i { class: "fa-solid fa-chevron-down absolute right-3 top-1/2 -translate-y-1/2 text-slate-500 text-xs pointer-events-none" },
            select {
                class: "appearance-none bg-white/5 border border-white/10 rounded-full py-2 pl-4 pr-9 text-white text-sm focus:outline-none focus:border-white/20 transition-colors cursor-pointer",
                value: "{value_str}",
                onchange: move |e| {
                    let picked = match e.value().as_str() {
                        "local" => SearchSource::Local,
                        "server" => SearchSource::Server,
                        "soundcloud" => SearchSource::SoundCloud,
                        _ => return,
                    };
                    source.set(picked);
                    // ONE write, not three. Each `config.write()` marks the
                    // signal dirty and re-runs every subscriber mid-change, so
                    // splitting this left observers seeing a half-applied state
                    // (a new active_source with source_explicitly_set still
                    // false), which is exactly what let the choice snap back.
                    let mut cfg = config;
                    let mut c = cfg.write();
                    c.search_source = picked;
                    match picked {
                        // Local/Server also drive the app-wide backend so the
                        // sidebar toggle and this dropdown can't disagree.
                        SearchSource::Local => {
                            c.active_source = MusicSource::Local;
                            c.source_explicitly_set = true;
                        }
                        SearchSource::Server => {
                            c.active_source = MusicSource::Server;
                            c.source_explicitly_set = true;
                        }
                        // Overlay sources render their own view and leave the
                        // configured backend alone.
                        SearchSource::SoundCloud => {}
                    }
                },
                onkeydown: move |e| e.stop_propagation(),
                // `selected` makes the <select> properly controlled — without it
                // the webview drops back to the first option (Local) on re-render.
                option { value: "local", selected: current == SearchSource::Local, "{i18n::t(\"local\")}" }
                if let Some(label) = server_label {
                    option { value: "server", selected: current == SearchSource::Server, "{label}" }
                }
                if soundcloud_ok {
                    option { value: "soundcloud", selected: current == SearchSource::SoundCloud, "SoundCloud" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_and_results_have_the_bar_everywhere() {
        // Both must agree, or the field would be rebuilt (and lose the cursor) on the
        // way from Home to the results.
        for mobile in [false, true] {
            assert!(shows_search_bar(Route::Home, mobile));
            assert!(shows_search_bar(Route::Search, mobile));
        }
    }

    #[test]
    fn pages_with_their_own_field_or_nothing_to_search_have_none() {
        for route in [Route::Settings, Route::Podcasts, Route::Audiobooks] {
            assert!(!shows_search_bar(route, false));
        }
        assert!(shows_search_bar(Route::Library, false));
        assert!(!shows_search_bar(Route::Library, true));
    }
}
