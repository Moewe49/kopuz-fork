//! Optional "Playlists" section of the sidebar, shared by the normal and the
//! modern layout. Off by default; playlist covers are a second opt-in.

use config::{AppConfig, MusicSource};
use dioxus::prelude::*;
use reader::models::{JellyfinPlaylist, Playlist};
use reader::{Library, PlaylistStore};

/// Rows beyond this are not rendered; a large server account can have hundreds
/// of playlists and the Playlists page is one click away.
const MAX_ROWS: usize = 60;
const COVER_PX: u32 = 96;

/// Cover of a local playlist: its own artwork, else the first track's album.
pub fn local_playlist_cover(
    playlist: &Playlist,
    library: &Library,
    size: Option<u32>,
) -> Option<utils::CoverUrl> {
    let url = |path: &std::path::PathBuf| match size {
        Some(px) => utils::format_artwork_thumb_url(Some(path), px),
        None => utils::format_artwork_url(Some(path)),
    };
    playlist.cover_path.as_ref().and_then(url).or_else(|| {
        let first_path = playlist.tracks.first()?;
        let track = library.tracks.iter().find(|t| t.path == *first_path)?;
        let album = library.albums.iter().find(|a| a.id == track.album_id)?;
        album.cover_path.as_ref().and_then(url)
    })
}

/// Cover of a server playlist: local override, server image, else first track.
pub fn server_playlist_cover(
    playlist: &JellyfinPlaylist,
    server_url: &str,
    access_token: Option<&str>,
    library: &Library,
    px: u32,
) -> Option<utils::CoverUrl> {
    if let Some(path) = &playlist.cover_path {
        return utils::format_artwork_url(Some(path));
    }
    if let Some(tag) = &playlist.image_tag {
        return utils::map_cover_url(Some(utils::jellyfin_image::jellyfin_image_url(
            server_url,
            &playlist.id,
            Some(tag.as_str()),
            access_token,
            px,
            80,
        )));
    }
    let first_track_id = playlist.tracks.first()?;
    let track = library
        .jellyfin_tracks
        .iter()
        .find(|t| t.path.to_string_lossy().contains(first_track_id.as_str()))?;
    let path_str = track.path.to_string_lossy();
    utils::map_cover_url(utils::jellyfin_image::track_cover_url_with_album_fallback(
        &path_str,
        &track.album_id,
        server_url,
        access_token,
        px,
        80,
    ))
}

#[derive(Clone, PartialEq)]
struct Row {
    id: String,
    name: String,
    cover: Option<utils::CoverUrl>,
    /// Holds songs from more than one source (YouTube + SoundCloud).
    mixed: bool,
    /// A smart playlist (rule-based, evaluated on open).
    smart: bool,
}

fn local_row(p: &Playlist, library: &Library, covers: bool) -> Row {
    Row {
        id: p.id.clone(),
        name: p.name.clone(),
        cover: covers
            .then(|| local_playlist_cover(p, library, Some(COVER_PX)))
            .flatten(),
        mixed: p
            .tracks
            .iter()
            .any(|t| server::soundcloud::is_soundcloud_path(&t.to_string_lossy())),
        smart: false,
    }
}

/// Server mode lists the server's playlists, then the mixed (all-portable)
/// local ones — those hold YouTube and SoundCloud songs side by side and play
/// the same in either mode, so hiding them in server mode would lose them.
fn rows(config: &AppConfig, store: &PlaylistStore, library: &Library, covers: bool) -> Vec<Row> {
    // Smart playlists come first: there are few of them and they would
    // otherwise be cut off behind hundreds of server playlists.
    let smart_rows = config.smart_playlists.iter().map(|p| Row {
        id: p.id.clone(),
        name: p.name.clone(),
        cover: None,
        mixed: false,
        smart: true,
    });
    let rest = regular_rows(config, store, library, covers);
    smart_rows.chain(rest).take(MAX_ROWS).collect()
}

fn regular_rows(
    config: &AppConfig,
    store: &PlaylistStore,
    library: &Library,
    covers: bool,
) -> Vec<Row> {
    if config.active_source == MusicSource::Server {
        let server_rows = config.server.iter().flat_map(|server| {
            store.jellyfin_playlists.iter().map(move |p| Row {
                id: p.id.clone(),
                name: p.name.clone(),
                cover: covers
                    .then(|| {
                        server_playlist_cover(
                            p,
                            &server.url,
                            server.access_token.as_deref(),
                            library,
                            COVER_PX,
                        )
                    })
                    .flatten(),
                mixed: store
                    .external_tracks
                    .get(&p.id)
                    .is_some_and(|v| !v.is_empty()),
                smart: false,
            })
        });
        let mixed_rows = crate::playlist_ops::visible_local_playlists(store, true)
            .into_iter()
            .map(|p| local_row(p, library, covers));
        server_rows.chain(mixed_rows).take(MAX_ROWS).collect()
    } else {
        store
            .playlists
            .iter()
            .take(MAX_ROWS)
            .map(|p| local_row(p, library, covers))
            .collect()
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct SidebarPlaylistsProps {
    /// Modern layout styling instead of the normal one.
    pub modern: bool,
    pub on_select: EventHandler<String>,
}

/// The playlist open on the Playlists page right now (None elsewhere). The
/// app root provides it so the sidebar can highlight that row.
#[derive(Clone, Copy)]
pub struct OpenPlaylist(pub Memo<Option<String>>);

#[component]
pub fn SidebarPlaylists(props: SidebarPlaylistsProps) -> Element {
    let config = use_context::<Signal<AppConfig>>();
    let store = try_consume_context::<Signal<PlaylistStore>>();
    let library = try_consume_context::<Signal<Library>>();
    let (Some(store), Some(library)) = (store, library) else {
        return rsx! {};
    };

    let (enabled, covers) = {
        let c = config.read();
        (c.show_sidebar_playlists, c.sidebar_playlist_covers)
    };
    if !enabled {
        return rsx! {};
    }
    let list = rows(&config.read(), &store.read(), &library.read(), covers);
    let selected = try_consume_context::<OpenPlaylist>().and_then(|o| o.0.read().clone());
    if list.is_empty() {
        return rsx! {};
    }

    let (row_class, text_class, icon_class) = if props.modern {
        (
            "flex items-center gap-3 cursor-pointer transition-colors mx-1 rounded-lg hover:bg-white/5",
            "text-sm font-medium truncate text-white/70",
            "text-white/40",
        )
    } else {
        (
            "flex items-center cursor-pointer rounded-lg transition-all duration-200 text-slate-400 hover:text-white/90 hover:bg-white/5",
            "ml-3 text-sm font-medium tracking-tight truncate",
            "text-slate-400",
        )
    };
    // Cover rows are one uniform height whether or not a playlist has art.
    let row_pad = if covers {
        "px-2.5 py-1.5"
    } else {
        "px-2.5 py-2"
    };

    rsx! {
        div { class: "mt-2 px-1",
            div { class: "px-3 pt-2 pb-1",
                span {
                    class: "text-[10px] font-bold tracking-widest uppercase text-white/30",
                    "{i18n::t(\"playlists\")}"
                }
            }
            div { class: "max-h-72 overflow-y-auto",
                for row in list {
                    {
                        let id = row.id.clone();
                        let menu_id = row.id.clone();
                        let active = selected.as_deref() == Some(row.id.as_str());
                        let smart = row.smart;
                        let icon = if smart { "fa-wand-magic-sparkles" } else { "fa-list" };
                        rsx! {
                            a {
                                key: "{row.id}",
                                class: if active { "{row_class} {row_pad} bg-white/10 text-white" } else { "{row_class} {row_pad}" },
                                title: "{row.name}",
                                onclick: move |_| props.on_select.call(id.clone()),
                                oncontextmenu: move |evt| {
                                    if smart {
                                        crate::smart_playlist_host::open_smart_menu(&evt, &menu_id);
                                    } else {
                                        crate::playlist_menu::open_playlist_menu(&evt, &menu_id, None);
                                    }
                                },
                                if covers {
                                    if let Some(src) = row.cover.clone() {
                                        img {
                                            class: "w-8 h-8 rounded object-cover shrink-0",
                                            src: "{src}",
                                            loading: "lazy",
                                            width: "32",
                                            height: "32",
                                        }
                                    } else {
                                        div {
                                            class: "w-8 h-8 shrink-0 flex items-center justify-center rounded bg-white/5 {icon_class}",
                                            i { class: "fa-solid {icon} text-sm" }
                                        }
                                    }
                                } else {
                                    div {
                                        class: "w-5 h-5 shrink-0 flex items-center justify-center {icon_class}",
                                        i { class: "fa-solid {icon} text-xs" }
                                    }
                                }
                                span { class: "{text_class} flex-1 min-w-0", "{row.name}" }
                                if row.mixed {
                                    i {
                                        class: "fa-brands fa-soundcloud text-[10px] text-orange-400/70 shrink-0 mr-1",
                                        title: "{i18n::t(\"mixed_playlist_hint\")}",
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
