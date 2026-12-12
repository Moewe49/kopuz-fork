//! Smart playlists on screen: the section on the Playlists page and the
//! detail view that evaluates a playlist and shows its tracks.

use config::AppConfig;
use config::smart_playlist::SmartPlaylist;
use dioxus::prelude::*;
use reader::{FavoritesStore, Library, PlaylistStore, Track};

use crate::smart_playlist_host::{open_smart_menu, request_edit, request_new, summary};
use crate::smart_playlist_model::{self as model, LibrarySource};

const CARD_CLASS: &str = "bg-white/5 border border-white/5 rounded-2xl p-4 hover:bg-white/10 transition-all cursor-pointer group relative";

/// The "Smart playlists" section of the Playlists page (local and server):
/// a header with the "New smart playlist" button and one card per playlist.
#[component]
pub fn SmartPlaylistsSection(
    config: Signal<AppConfig>,
    mut selected_playlist_id: Signal<Option<String>>,
) -> Element {
    let (playlists, source) = {
        let conf = config.read();
        (conf.smart_playlists.clone(), model::library_source(&conf))
    };

    rsx! {
        div { class: "mb-8",
            div { class: "flex items-center justify-between mb-4",
                h2 { class: "text-sm font-semibold text-white/40 uppercase tracking-widest",
                    "{i18n::t(\"smart_playlists\")}"
                }
                button {
                    class: "text-sm text-indigo-300 hover:text-indigo-200 hover:bg-white/10 transition-colors px-3 py-1.5 rounded-full flex items-center gap-2",
                    onclick: move |_| request_new(),
                    i { class: "fa-solid fa-wand-magic-sparkles text-xs" }
                    "{i18n::t(\"new_smart_playlist\")}"
                }
            }
            if source == LibrarySource::Unsupported {
                p { class: "text-sm text-white/40 mb-4", "{i18n::t(\"smart_unsupported_source\")}" }
            }
            if playlists.is_empty() {
                p { class: "text-sm text-white/30", "{i18n::t(\"smart_empty_hint\")}" }
            } else {
                div { class: "grid grid-cols-2 md:grid-cols-3 lg:grid-cols-4 gap-6",
                    for playlist in playlists {
                        SmartCard { key: "{playlist.id}", playlist, selected_playlist_id }
                    }
                }
            }
        }
    }
}

#[component]
fn SmartCard(playlist: SmartPlaylist, mut selected_playlist_id: Signal<Option<String>>) -> Element {
    let id_click = playlist.id.clone();
    let id_ctx = playlist.id.clone();
    let id_more = playlist.id.clone();
    let description = summary(&playlist);
    rsx! {
        div {
            class: CARD_CLASS,
            onclick: move |_| selected_playlist_id.set(Some(id_click.clone())),
            oncontextmenu: move |evt| open_smart_menu(&evt, &id_ctx),
            div {
                class: "mb-4 w-full h-32 rounded-xl flex items-center justify-center",
                style: "background: color-mix(in srgb, var(--color-indigo-500), transparent 80%); color: var(--color-indigo-400)",
                i { class: "fa-solid fa-wand-magic-sparkles text-2xl" }
            }
            div { class: "flex items-start justify-between gap-2",
                div { class: "min-w-0 flex-1",
                    h3 {
                        class: "text-xl font-bold text-white mb-1 truncate",
                        title: "{playlist.name}",
                        "{playlist.name}"
                    }
                    p { class: "text-sm text-slate-400 truncate", "{description}" }
                }
                button {
                    class: "w-8 h-8 shrink-0 flex items-center justify-center rounded-full hover:bg-white/10 text-slate-400 hover:text-white transition-colors opacity-0 group-hover:opacity-100 focus:opacity-100",
                    title: i18n::t("playlist_more"),
                    aria_label: i18n::t("playlist_more"),
                    onclick: move |evt| open_smart_menu(&evt, &id_more),
                    i { class: "fa-solid fa-ellipsis-vertical" }
                }
            }
        }
    }
}

/// Cover of a smart playlist: the album art of its first track.
fn cover_for(
    first: Option<&Track>,
    lib: &Library,
    conf: &AppConfig,
    source: LibrarySource,
) -> Option<utils::CoverUrl> {
    let t = first?;
    match source {
        LibrarySource::Local => {
            let album = lib.albums.iter().find(|a| a.id == t.album_id)?;
            utils::format_artwork_url(album.cover_path.as_ref())
        }
        LibrarySource::Server => {
            let server = conf.server.as_ref()?;
            utils::jellyfin_image::track_cover_url_with_album_fallback(
                &t.path.to_string_lossy(),
                &t.album_id,
                &server.url,
                server.access_token.as_deref(),
                512,
                90,
            )
            .map(|s| std::sync::Arc::from(s.as_str()))
        }
        LibrarySource::Unsupported => None,
    }
}

/// Detail view: evaluates the playlist when opened (never cached) and shows
/// the result in the regular track list, with Play / Shuffle from its header.
#[component]
pub fn SmartPlaylistDetail(
    playlist_id: String,
    config: Signal<AppConfig>,
    library: Signal<Library>,
    playlist_store: Signal<PlaylistStore>,
    on_close: EventHandler<()>,
) -> Element {
    let favorites = use_context::<Signal<FavoritesStore>>();

    // `config` changes on every completed play; the memo only fires when this
    // playlist's own definition changes (e.g. after Edit).
    let id = playlist_id.clone();
    let definition = use_memo(move || {
        config
            .read()
            .smart_playlists
            .iter()
            .find(|p| p.id == id)
            .cloned()
    });

    let skips = use_resource(|| async {
        tokio::task::spawn_blocking(model::load_skip_counts)
            .await
            .unwrap_or_default()
    });

    // History and favourites are read once per evaluation (peek), so the list
    // does not shift under the user while a track they just heard finishes.
    let tracks = use_memo(move || -> Option<Vec<Track>> {
        let playlist = definition()?;
        let skips = skips.read();
        let skips = skips.as_ref()?;
        let lib = library.read();
        Some(model::evaluate_playlist(
            &playlist,
            &lib,
            &config.peek(),
            &favorites.peek(),
            skips,
        ))
    });

    let Some(playlist) = definition() else {
        return rsx! { div { "{i18n::t(\"playlist_not_found\")}" } };
    };

    let id_menu = playlist.id.clone();
    let id_edit = playlist.id.clone();
    let (source, cover) = {
        let conf = config.read();
        let source = model::library_source(&conf);
        let list = tracks.read();
        let cover = cover_for(
            list.as_ref().and_then(|l| l.first()),
            &library.read(),
            &conf,
            source,
        );
        (source, cover)
    };
    let list = tracks.read().clone().unwrap_or_default();
    let mut description = summary(&playlist);
    if source == LibrarySource::Unsupported {
        description = i18n::t("smart_unsupported_source");
    } else if tracks.read().is_none() {
        description = i18n::t("smart_preview_loading");
    }

    rsx! {
        crate::track_list_view::TrackListView {
            name: playlist.name.clone(),
            description,
            cover_url: cover,
            back_label: i18n::t("back_to_playlists"),
            tracks: list,
            library,
            playlist_store,
            on_close,
            on_playlist_menu: move |evt: MouseEvent| open_smart_menu(&evt, &id_menu),
            actions: rsx! {
                button {
                    class: "px-4 h-12 rounded-full border border-white/20 hover:border-white/50 text-white/70 hover:text-white flex items-center gap-2 text-sm transition-colors",
                    onclick: move |_| request_edit(&id_edit),
                    i { class: "fa-solid fa-pen" }
                    "{i18n::t(\"edit\")}"
                }
            },
        }
    }
}
